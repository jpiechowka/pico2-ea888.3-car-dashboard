#![feature(
    marked_unchecked_type_aliases,
    multiple_supertrait_upcastable,
    must_not_suspend,
    non_exhaustive_omitted_patterns_lint,
    strict_provenance_lints,
    supertrait_item_shadowing,
    unqualified_local_imports
)]
#![cfg_attr(doc, feature(rustdoc_missing_doc_code_examples))]
#![cfg_attr(doc, deny(rustdoc::missing_doc_code_examples))]
#![doc(test(attr(deny(warnings))))]
#![deny(unsafe_code)]
//! Dedicated browser worker for bounded source-artwork conversion.
//! Messages carry an `ArrayBuffer` source and JSON options; replies transfer converted
//! asset bytes or a diagnostic. The owning browser adapter handles timeout, worker
//! termination and revision admission; this worker never publishes editor state.
#[cfg(not(target_arch = "wasm32"))]
/// Native placeholder; conversion tests call the shared conversion crate directly.
const fn main() {}

#[cfg(target_arch = "wasm32")]
/// Install a worker-lifetime message listener, then announce readiness.
///
/// Source buffers are limited by `MAX_SOURCE_BYTES` and options by 1024 UTF-16 code
/// units before JSON parsing. Conversion errors become error replies; post failures
/// close the worker and must be detected by the owner's timeout. A synchronous
/// conversion cannot observe cancellation; its owner terminates the whole worker.
fn main() {
    use dashboard_configurator::artwork_draft::WorkerSummary;
    use dashboard_startup_tools::{MAX_SOURCE_BYTES, Options, convert};
    use js_sys::{ArrayBuffer, JsString, Reflect, Uint8Array};
    use wasm_bindgen::closure::Closure;
    use wasm_bindgen::{JsCast as _, JsValue};
    let scope: web_sys::DedicatedWorkerGlobalScope = js_sys::global().unchecked_into();
    let sender = scope.clone();
    let listener = Closure::<dyn FnMut(web_sys::MessageEvent)>::new(move |event: web_sys::MessageEvent| {
        let result = (|| -> Result<_, String> {
            let data = event.data();
            // Report the rejected field without echoing private source bytes or JS objects.
            let source = Reflect::get(&data, &"source".into())
                .map_err(|_exception| "Missing source")?
                .dyn_into::<ArrayBuffer>()
                .map_err(|_value| "Invalid source buffer")?;
            if usize::try_from(source.byte_length()).map_err(|_overflow| "Source exceeds 8 MiB")? > MAX_SOURCE_BYTES {
                return Err("Source exceeds 8 MiB".into());
            }
            let raw = Reflect::get(&data, &"options".into()).map_err(|_exception| "Missing options")?;
            if !raw.is_string() {
                return Err("Invalid options".into());
            }
            let text: JsString = raw.unchecked_into();
            if text.length() > 1024 {
                return Err("Options too large".into());
            }
            let options: Options = serde_json::from_str(&String::from(text)).map_err(|_parse| "Invalid options")?;
            let converted = convert(&Uint8Array::new(&source).to_vec(), &options).map_err(|error| error.to_string())?;
            let summary = serde_json::to_string(&WorkerSummary::from(&converted))
                .map_err(|error| format!("Cannot serialize conversion summary: {error}"))?;
            Ok((converted, summary))
        })();
        let reply = js_sys::Object::new();
        match result {
            Ok((converted, summary)) => {
                let bytes = Uint8Array::from(converted.asset.as_slice());
                let buffer = bytes.buffer();
                let transfer = js_sys::Array::of1(&buffer);
                if !matches!(Reflect::set(&reply, &"asset".into(), &buffer), Ok(true))
                    || !matches!(Reflect::set(&reply, &"summary".into(), &summary.into()), Ok(true))
                    || sender.post_message_with_transfer(&reply, &transfer).is_err()
                {
                    // A broken reply channel leaves only the owner's deadline authoritative.
                    sender.close();
                }
            }
            Err(error) => {
                if !matches!(Reflect::set(&reply, &"error".into(), &error.into()), Ok(true))
                    || sender.post_message(&reply).is_err()
                {
                    sender.close();
                }
            }
        }
    });
    scope.set_onmessage(Some(listener.as_ref().unchecked_ref()));
    listener.forget();
    if scope.post_message(&JsValue::from_str("ready")).is_err() {
        scope.close();
    }
}
