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
//! Messages carry an ArrayBuffer source and JSON options; replies transfer converted
//! asset bytes or a diagnostic. The owning browser adapter handles timeout, worker
//! termination and revision admission; this worker never publishes editor state.
#[cfg(not(target_arch = "wasm32"))]
/// Native placeholder; conversion tests call the shared conversion crate directly.
fn main() {}

#[cfg(target_arch = "wasm32")]
/// Install a worker-lifetime message listener, then announce readiness.
/// Source buffers are limited by `MAX_SOURCE_BYTES` and options by 1024 UTF-16 code
/// units before JSON parsing. Conversion errors become error replies; post failures
/// close the worker and must be detected by the owner's timeout. A synchronous
/// conversion cannot observe cancellation; its owner terminates the whole worker.
fn main() {
    use dashboard_configurator::artwork_draft::WorkerSummary;
    use dashboard_startup_tools::{MAX_SOURCE_BYTES, Options, convert};
    use wasm_bindgen::closure::Closure;
    use wasm_bindgen::{JsCast, JsValue};
    let scope: web_sys::DedicatedWorkerGlobalScope = js_sys::global().unchecked_into();
    let sender = scope.clone();
    let listener = Closure::<dyn FnMut(web_sys::MessageEvent)>::new(move |event: web_sys::MessageEvent| {
        let result = (|| -> Result<_, String> {
            let data = event.data();
            let source = js_sys::Reflect::get(&data, &"source".into())
                .map_err(|_| "Missing source")?
                .dyn_into::<js_sys::ArrayBuffer>()
                .map_err(|_| "Invalid source buffer")?;
            if source.byte_length() as usize > MAX_SOURCE_BYTES {
                return Err("Source exceeds 8 MiB".into());
            }
            let options = js_sys::Reflect::get(&data, &"options".into()).map_err(|_| "Missing options")?;
            if !options.is_string() {
                return Err("Invalid options".into());
            }
            let options: js_sys::JsString = options.unchecked_into();
            if options.length() > 1024 {
                return Err("Options too large".into());
            }
            let options: Options = serde_json::from_str(&String::from(options)).map_err(|_| "Invalid options")?;
            convert(&js_sys::Uint8Array::new(&source).to_vec(), &options).map_err(|e| e.to_string())
        })();
        let reply = js_sys::Object::new();
        match result {
            Ok(converted) => {
                let bytes = js_sys::Uint8Array::from(converted.asset.as_slice());
                let buffer = bytes.buffer();
                let summary = serde_json::to_string(&WorkerSummary::from(&converted)).expect("finite summary");
                let transfer = js_sys::Array::of1(&buffer);
                if !matches!(js_sys::Reflect::set(&reply, &"asset".into(), &buffer), Ok(true))
                    || !matches!(
                        js_sys::Reflect::set(&reply, &"summary".into(), &summary.into()),
                        Ok(true)
                    )
                    || sender.post_message_with_transfer(&reply, &transfer).is_err()
                {
                    // A broken reply channel leaves only the owner's deadline authoritative.
                    sender.close();
                }
            }
            Err(error) => {
                if !matches!(js_sys::Reflect::set(&reply, &"error".into(), &error.into()), Ok(true))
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
