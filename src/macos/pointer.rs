// Keep a short path for View → Zoom to Face. AppKit observes movement without
// scheduling a Rune frame or picking triangles until the command is invoked.
use block2::RcBlock;
use glam::Vec2;
use objc2::{MainThreadMarker, rc::Retained, runtime::AnyObject};
use objc2_app_kit::{NSApplication, NSEvent, NSEventMask, NSWindow};
use std::{cell::RefCell, collections::VecDeque, ptr::NonNull};

thread_local! {
    static PATH: RefCell<VecDeque<Vec2>> = const { RefCell::new(VecDeque::new()) };
    static MONITOR: Option<Retained<AnyObject>> = {
        let observe = RcBlock::new(|event: NonNull<NSEvent>| {
            // SAFETY: AppKit delivers a live event on the application's main thread.
            let e = unsafe { event.as_ref() };
            if let Some(window) = e.window(MainThreadMarker::new().unwrap())
                && window.isKeyWindow()
            {
                let p = e.locationInWindow();
                PATH.with_borrow_mut(|path| {
                    let point = Vec2::new(p.x as f32, p.y as f32);
                    if path.back().is_none_or(|last| point.distance_squared(*last) >= 16.) {
                        if path.len() == 256 { path.pop_front(); }
                        path.push_back(point);
                    }
                });
            }
            event.as_ptr()
        });
        // SAFETY: The block returns the original event untouched and is retained by AppKit.
        unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::MouseMoved, &observe) }
    };
}

pub fn focus() {
    MONITOR.with(|_| {});
    PATH.with_borrow_mut(VecDeque::clear);
}

fn key_window() -> Option<Retained<NSWindow>> {
    NSApplication::sharedApplication(MainThreadMarker::new()?).keyWindow()
}

pub fn find(history: bool, mut accept: impl FnMut(Vec2, Vec2) -> bool) -> bool {
    let Some(window) = key_window() else {
        return false;
    };
    let rect = window.contentLayoutRect();
    let size = Vec2::new(rect.size.width as f32, rect.size.height as f32);
    let mut visit = |p: Vec2| {
        let local = p - Vec2::new(rect.origin.x as f32, rect.origin.y as f32);
        let point = Vec2::new(local.x, size.y - local.y);
        point.min_element() >= 0. && point.cmplt(size).all() && accept(point, size)
    };
    if history {
        let points = PATH.with_borrow(Clone::clone);
        points.into_iter().rev().any(visit)
    } else {
        let p = window.mouseLocationOutsideOfEventStream();
        visit(Vec2::new(p.x as f32, p.y as f32))
    }
}
