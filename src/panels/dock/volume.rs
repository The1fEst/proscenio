use gtk4::prelude::*;
use std::rc::Rc;

use super::Dock;
use super::buttons::AppButton;
use crate::services::media::appvolume::AppVolumeStepper;
use crate::ui::widgets::input::scrollsteps::{self, VALUE_STEP_PIXELS};

impl Dock {
    pub(super) fn add_volume_scroll(&self, entry: &Rc<AppButton>) {
        let Some(audio) = self.audio.clone() else {
            return;
        };
        let stepper = AppVolumeStepper::new(audio, entry.id.clone(), {
            let entry = Rc::downgrade(entry);
            move |app_volume| {
                if let Some(button) = entry.upgrade()
                    && (app_volume.level.is_some() || !button.windows.borrow().is_empty())
                {
                    button.volume_indicator.show(app_volume.level);
                }
            }
        });
        let wheel = scrollsteps::build(
            VALUE_STEP_PIXELS,
            gtk4::glib::Propagation::Stop,
            move |step_count| {
                for _ in 0..step_count.unsigned_abs() {
                    stepper.step(step_count < 0);
                }
            },
        );
        entry.button.add_controller(wheel);
    }
}
