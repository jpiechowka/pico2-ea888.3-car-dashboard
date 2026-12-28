//! Core0 input-peripheral tasks and bounded publication queues.
/// Core0 encoder polling, bounded event publication and maintenance parking.
pub(crate) mod encoder;

pub(crate) use self::encoder::{ENCODER_EVENTS, encoder_task};
