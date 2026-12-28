
# Examples

Framing preserves the first sequence number. Invalid sequences and truncated bodies fail before transcript admission.

```rust
use dashboard_helper_protocol::{AttemptId,Sha256,Error,setup::{SetupLeaseFrame,SetupLeaseMessage,SetupCloseDisposition,encode_private,decode_private}};
let record=AttemptId::new("a".repeat(32)).and_then(|attempt_id|{
    Ok(SetupLeaseFrame{schema_version:1,attempt_id,context_sha256:Sha256::new("b".repeat(64))?,
        peer_slot:0,message_no:1,body:SetupLeaseMessage::Close{disposition:SetupCloseDisposition::Cancelled}})
});
let restored=record.as_ref().map_err(|error|*error).and_then(encode_private)
    .and_then(|bytes|decode_private::<SetupLeaseFrame>(&bytes));
assert!(matches!(restored,Ok(frame) if frame.message_no==1),"framing retains sequence");
let invalid=record.and_then(|mut frame|{frame.message_no=0;encode_private(&frame)});
assert_eq!(invalid,Err(Error::Schema),"sequence zero cannot be encoded");
assert!(decode_private::<SetupLeaseFrame>(&[1,0,0,0]).is_err(),"missing body");
```
