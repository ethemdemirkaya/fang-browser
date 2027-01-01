//! Events of transitions and animations.

use crate::Page;
use crate::events::{Init, fire};
use crate::run::Scripts;
use crate::table::Class;
use crate::world::{Target, page};
use fang_css::{MotionEvent, MotionKind, Part};
use fang_js::Res;

impl Scripts {
    /// A transition or an animation of the page began or ended.
    pub fn moved(&mut self, page_of: Box<dyn Page>, event: &MotionEvent) -> Box<dyn Page> {
        self.give(page_of);
        let (name, class, field) = match event.kind {
            MotionKind::TransitionRun => ("transitionrun", Class::TransitionEvent, "propertyName"),
            MotionKind::TransitionStart => {
                ("transitionstart", Class::TransitionEvent, "propertyName")
            }
            MotionKind::TransitionEnd => ("transitionend", Class::TransitionEvent, "propertyName"),
            MotionKind::TransitionCancel => {
                ("transitioncancel", Class::TransitionEvent, "propertyName")
            }
            MotionKind::AnimationStart => {
                ("animationstart", Class::AnimationEvent, "animationName")
            }
            MotionKind::AnimationIteration => {
                ("animationiteration", Class::AnimationEvent, "animationName")
            }
            MotionKind::AnimationEnd => ("animationend", Class::AnimationEvent, "animationName"),
            MotionKind::AnimationCancel => {
                ("animationcancel", Class::AnimationEvent, "animationName")
            }
        };
        if self.is_heard(Some(event.node), name) {
            self.task(|vm| -> Res<bool> {
                // Scripts may have removed it after the last event.
                if !page(vm).doc().contains(event.node) {
                    return Ok(false);
                }
                let part = match event.part {
                    Part::Own => "",
                    Part::Before => "::before",
                    Part::After => "::after",
                };
                let what = vm.string(&event.name);
                let part = vm.string(part);
                let init = Init::new(class)
                    .bubbles()
                    .with(field, what)
                    .with("elapsedTime", f64::from(event.elapsed).into())
                    .with("pseudoElement", part);
                fire(vm, Target::Node(event.node), name, init)
            });
        }
        self.take()
    }
}
