use gtk4::gdk::ScrollUnit;
use gtk4::glib;
use std::cell::RefCell;
use std::rc::Rc;

pub const VALUE_STEP_PIXELS: f64 = 15.0;
pub const ITEM_STEP_PIXELS: f64 = 90.0;
const ROUNDING_TOLERANCE_STEPS: f64 = 1e-6;

pub struct StepAccumulator {
    pixels_per_step: f64,
    partial_step: f64,
}

impl StepAccumulator {
    pub fn new(pixels_per_step: f64) -> Self {
        StepAccumulator {
            pixels_per_step,
            partial_step: 0.0,
        }
    }

    pub fn reset(&mut self) {
        self.partial_step = 0.0;
    }

    pub fn push(&mut self, delta: f64, unit: ScrollUnit) -> i32 {
        if delta == 0.0 {
            return 0;
        }
        if delta * self.partial_step < 0.0 {
            self.reset();
        }
        self.partial_step += if unit == ScrollUnit::Surface {
            delta / self.pixels_per_step
        } else {
            delta
        };
        let step_count =
            (self.partial_step + ROUNDING_TOLERANCE_STEPS.copysign(self.partial_step)).trunc();
        self.partial_step -= step_count;
        if self.partial_step.abs() < ROUNDING_TOLERANCE_STEPS {
            self.reset();
        }
        step_count as i32
    }
}

pub fn build(
    pixels_per_step: f64,
    zero_delta_propagation: glib::Propagation,
    on_steps: impl Fn(i32) + 'static,
) -> gtk4::EventControllerScroll {
    let controller = gtk4::EventControllerScroll::new(gtk4::EventControllerScrollFlags::VERTICAL);
    let accumulator = Rc::new(RefCell::new(StepAccumulator::new(pixels_per_step)));
    controller.connect_scroll_begin({
        let accumulator = accumulator.clone();
        move |_| accumulator.borrow_mut().reset()
    });
    controller.connect_scroll_end({
        let accumulator = accumulator.clone();
        move |_| accumulator.borrow_mut().reset()
    });
    controller.connect_scroll(move |controller, _, delta| {
        if delta == 0.0 {
            return zero_delta_propagation;
        }
        let step_count = accumulator.borrow_mut().push(delta, controller.unit());
        if step_count != 0 {
            on_steps(step_count);
        }
        glib::Propagation::Stop
    });
    controller
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHEEL: ScrollUnit = ScrollUnit::Wheel;
    const SURFACE: ScrollUnit = ScrollUnit::Surface;

    fn check(pixels_per_step: f64, unit: ScrollUnit, cases: &[(&[f64], &[i32])]) {
        for (deltas, expected) in cases {
            let mut accumulator = StepAccumulator::new(pixels_per_step);
            let step_counts: Vec<i32> = deltas
                .iter()
                .map(|&delta| accumulator.push(delta, unit))
                .collect();
            assert_eq!(step_counts, *expected, "{deltas:?} at {pixels_per_step}");
        }
    }

    #[test]
    fn a_wheel_steps_once_per_whole_notch() {
        let third_notch = 1.0 / 3.0;
        check(
            VALUE_STEP_PIXELS,
            WHEEL,
            &[
                (&[1.0, 1.0, -1.0], &[1, 1, -1]),
                (&[third_notch, third_notch, third_notch], &[0, 0, 1]),
                (&[-0.25, -0.25, -0.25, -0.25], &[0, 0, 0, -1]),
                (&[0.1; 10], &[0, 0, 0, 0, 0, 0, 0, 0, 0, 1]),
                (&[3.0], &[3]),
            ],
        );
    }

    #[test]
    fn a_touchpad_steps_once_per_distance() {
        check(
            VALUE_STEP_PIXELS,
            SURFACE,
            &[
                (&[4.0, 4.0, 4.0, 4.0, 4.0], &[0, 0, 0, 1, 0]),
                (&[-5.0, -5.0, -5.0], &[0, 0, -1]),
                (&[14.0, 14.0, 2.0], &[0, 1, 1]),
                (&[47.0, 13.0], &[3, 1]),
            ],
        );
        check(
            ITEM_STEP_PIXELS,
            SURFACE,
            &[
                (&[30.0, 30.0, 29.0, 1.0], &[0, 0, 0, 1]),
                (&[-200.0], &[-2]),
            ],
        );
    }

    #[test]
    fn a_reversal_or_a_zero_delta_takes_no_step() {
        check(
            VALUE_STEP_PIXELS,
            SURFACE,
            &[
                (&[10.0, -10.0, -5.0], &[0, 0, -1]),
                (&[10.0, 0.0, 5.0], &[0, 0, 1]),
                (&[0.0], &[0]),
            ],
        );
    }

    #[test]
    fn a_new_gesture_drops_the_remainder() {
        let mut accumulator = StepAccumulator::new(VALUE_STEP_PIXELS);
        assert_eq!(accumulator.push(10.0, SURFACE), 0);
        accumulator.reset();
        assert_eq!(accumulator.push(10.0, SURFACE), 0);
        assert_eq!(accumulator.push(5.0, SURFACE), 1);
    }
}
