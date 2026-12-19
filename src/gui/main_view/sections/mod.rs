//! Open full-bleed Control Center sections, split by screen responsibility.

mod doctor;
mod logs;
mod overview;
mod proxy;

pub(super) use doctor::{activity_inspector_section, doctor_section};
pub(super) use logs::logs_screen;
pub(super) use overview::{components_section, system_section};
pub(super) use proxy::proxy_section;
