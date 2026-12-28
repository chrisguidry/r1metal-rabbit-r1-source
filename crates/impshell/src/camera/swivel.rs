use crate::sys;
use r1_funcore::hw::camera::swivel::{Motion, Step, to_order};
use std::fs;
use std::io;
use std::thread;

const ANGLE: &str = "/sys/devices/platform/step_motor_ms35774/orientation";

// Turns the camera to `target` degrees; returns once it stands there.
pub(super) fn turn(target: u32) -> io::Result<()> {
    let start = sys::read_number(ANGLE)?;
    if let Some(order) = to_order(start, target) {
        fs::write(ANGLE, order)?;
    }
    let motion = Motion::new(start, target, sys::monotonic());
    loop {
        match motion.next_step(sys::read_number(ANGLE)?, sys::monotonic()) {
            Step::Reached => return Ok(()),
            Step::Wait(poll) => thread::sleep(poll),
            Step::Late(text) => return Err(io::Error::other(text)),
        }
    }
}
