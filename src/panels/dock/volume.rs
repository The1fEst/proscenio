use gtk4::prelude::*;
use std::rc::Rc;

use super::Dock;
use super::buttons::AppButton;
use crate::services::media::appvolume::AppVolumeStepper;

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
        let wheel = gtk4::EventControllerScroll::new(gtk4::EventControllerScrollFlags::VERTICAL);
        wheel.connect_scroll(move |_, _, delta| {
            if delta != 0.0 {
                stepper.step(delta < 0.0);
            }
            gtk4::glib::Propagation::Stop
        });
        entry.button.add_controller(wheel);
    }
}
