use std::collections::{BTreeMap, HashSet};
use std::time::{Duration, Instant};

use cfrd_protocol::{InputEvent, KeyCode, MouseButton};
use eframe::egui;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TouchPointerMode {
    /// Direct touchscreen:
    /// - 1-finger tap = Left Click
    /// - 1-finger double-tap = Snapped Double-Click
    /// - 1-finger long-press (0.45s) = Right Click (with live charging ring)
    /// - 1-finger drag = Left-Button Drag (select text / move window)
    /// - 2-finger tap = Instant Right Click
    /// - 2-finger pinch = Zoom (100%–500%), 2-finger drag = Pan (zoomed) or Scroll (100%)
    /// - 3-finger tap = Toggle Quick-Type Keyboard
    #[default]
    LeftClick,
    /// 1-finger pan when zoomed in (or scroll at 100%), tap = Left Click,
    /// double-tap = Double-Click, double-tap-and-drag = Left Drag, long-press = Right Click.
    Pan,
    /// Tap = Right Click (2-finger gestures still active).
    RightClick,
    /// 1-finger drag = mouse scroll wheel, quick tap = Left Click.
    Scroll,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TouchVisualKind {
    Tap,
    DoubleTap,
    RightClick,
}

#[derive(Debug, Clone, Copy)]
pub struct ViewportGesture {
    pub zoom_delta: f32,
    pub zoom_pivot: Option<egui::Pos2>,
    pub pan_delta: egui::Vec2,
    /// Brief visual feedback ripple at a touch gesture location.
    pub visual_feedback: Option<(egui::Pos2, TouchVisualKind)>,
    /// Live charging ring `(pos, progress 0.0..=1.0)` while holding 1 finger for Right-Click.
    pub long_press_charge: Option<(egui::Pos2, f32)>,
    /// True while waiting for long-press timer to mature (UI should schedule repaint).
    pub pending_long_press: bool,
    /// Triggered by a 3-finger quick tap to toggle the on-screen Quick-Type keyboard.
    pub toggle_keyboard: bool,
    /// Triggered by swiping down from the top edge or a 4-finger tap to show/toggle the HUD toolbar.
    pub toggle_hud: bool,
    /// True if a live keyboard event consumed active sticky modifiers (Ctrl/Shift/Alt).
    pub consumed_sticky_modifiers: bool,
}

impl Default for ViewportGesture {
    fn default() -> Self {
        Self {
            zoom_delta: 1.0,
            zoom_pivot: None,
            pan_delta: egui::Vec2::ZERO,
            visual_feedback: None,
            long_press_charge: None,
            pending_long_press: false,
            toggle_keyboard: false,
            toggle_hud: false,
            consumed_sticky_modifiers: false,
        }
    }
}

struct SingleTouchState {
    id: egui::TouchId,
    start_pos: egui::Pos2,
    last_pos: egui::Pos2,
    started_at: Instant,
    dragging: bool,
    left_button_down: bool,
    right_clicked: bool,
    /// True when this touch started quickly after a previous left-tap (enables double-tap-and-drag).
    is_second_tap_candidate: bool,
    snapped_norm: Option<(f32, f32)>,
}

struct MultiTouchTracker {
    max_fingers: usize,
    started_at: Instant,
    start_center: egui::Pos2,
    start_dist: f32,
    prev_center: egui::Pos2,
    prev_dist: f32,
    max_center_move: f32,
    pinch_unlocked: bool,
    scroll_unlocked: bool,
}

#[derive(Default)]
pub struct InputTranslator {
    ctrl_down: bool,
    shift_down: bool,
    alt_down: bool,
    pressed_keys: HashSet<KeyCode>,
    /// Keys whose press was already emitted as a complete press+release via `Event::Text`
    /// (so their trailing `pressed: false` key-up event is ignored cleanly).
    text_handled_keys: HashSet<KeyCode>,
    last_mouse_pos: Option<(f32, f32)>,
    last_mouse_send: Option<Instant>,
    scroll_accum_x: f32,
    scroll_accum_y: f32,

    // Desktop pointer emulation when touch bar modes are toggled with a mouse
    mouse_scroll_active: bool,
    mouse_scroll_last: Option<egui::Pos2>,
    mouse_right_pressed: bool,

    // Native multi-touch gesture engine (Android / touchscreens)
    active_touches: BTreeMap<egui::TouchId, (egui::Pos2, Instant)>,
    single_touch: Option<SingleTouchState>,
    multi_touch: Option<MultiTouchTracker>,
    multi_touch_moved_this_frame: bool,
    last_touch_activity: Option<Instant>,
    /// Tracks recent tap `(screen_pos, remote_norm_pos, button, time)` so double/triple taps
    /// snap to the exact same remote pixel and pass strict OS double-click distance limits.
    last_tap: Option<(egui::Pos2, (f32, f32), MouseButton, Instant)>,
}

/// Tuned touch thresholds: responsive drag start, generous tap/double-tap slop,
/// and strict pinch-vs-scroll separation so 2-finger scroll never jitters into zoom.
const TOUCH_DRAG_THRESHOLD_PX: f32 = 12.0;
const TOUCH_LONG_PRESS_TOLERANCE_PX: f32 = 20.0;
const TOUCH_LONG_PRESS_CHARGE_START_MS: u64 = 150;
const TOUCH_LONG_PRESS_MS: u64 = 450;
const TOUCH_DOUBLE_TAP_MS: u64 = 500;
const TOUCH_DOUBLE_TAP_RADIUS_PX: f32 = 40.0;
const TWO_FINGER_TAP_MAX_MS: u64 = 320;
const TWO_FINGER_TAP_MAX_MOVE_PX: f32 = 22.0;
const THREE_FINGER_TAP_MAX_MS: u64 = 360;
const PINCH_UNLOCK_DIST_PX: f32 = 20.0;
const PINCH_UNLOCK_RATIO_DELTA: f32 = 0.14;

impl InputTranslator {
    pub fn reset(&mut self) {
        self.ctrl_down = false;
        self.shift_down = false;
        self.alt_down = false;
        self.pressed_keys.clear();
        self.text_handled_keys.clear();
        self.last_mouse_pos = None;
        self.scroll_accum_x = 0.0;
        self.scroll_accum_y = 0.0;
        self.mouse_scroll_active = false;
        self.mouse_scroll_last = None;
        self.mouse_right_pressed = false;
        self.active_touches.clear();
        self.single_touch = None;
        self.multi_touch = None;
        self.multi_touch_moved_this_frame = false;
        self.last_tap = None;
    }

    fn norm_pos(pos: egui::Pos2, image_rect: egui::Rect) -> (f32, f32) {
        let nx = ((pos.x - image_rect.left()) / image_rect.width().max(1.0)).clamp(0.0, 1.0);
        let ny = ((pos.y - image_rect.top()) / image_rect.height().max(1.0)).clamp(0.0, 1.0);
        (nx, ny)
    }

    fn sync_modifiers(&mut self, mods: egui::Modifiers, out: &mut Vec<InputEvent>) {
        let ctrl = mods.ctrl || mods.command;
        if ctrl != self.ctrl_down {
            self.ctrl_down = ctrl;
            out.push(InputEvent::Key {
                code: KeyCode::ControlLeft,
                pressed: ctrl,
            });
        }
        if mods.shift != self.shift_down {
            self.shift_down = mods.shift;
            out.push(InputEvent::Key {
                code: KeyCode::ShiftLeft,
                pressed: mods.shift,
            });
        }
        if mods.alt != self.alt_down {
            self.alt_down = mods.alt;
            out.push(InputEvent::Key {
                code: KeyCode::AltLeft,
                pressed: mods.alt,
            });
        }
    }

    fn press_key(&mut self, code: KeyCode, out: &mut Vec<InputEvent>) {
        self.pressed_keys.insert(code);
        out.push(InputEvent::Key {
            code,
            pressed: true,
        });
    }

    fn release_key(&mut self, code: KeyCode, out: &mut Vec<InputEvent>) {
        self.pressed_keys.remove(&code);
        out.push(InputEvent::Key {
            code,
            pressed: false,
        });
    }

    fn push_scroll_pixels(&mut self, dx: f32, dy: f32, out: &mut Vec<InputEvent>) {
        self.scroll_accum_x += dx / 14.0;
        self.scroll_accum_y += dy / 14.0;
        let step_x = self.scroll_accum_x.trunc();
        let step_y = self.scroll_accum_y.trunc();
        if step_x != 0.0 || step_y != 0.0 {
            self.scroll_accum_x -= step_x;
            self.scroll_accum_y -= step_y;
            out.push(InputEvent::MouseScroll {
                delta_x: step_x,
                delta_y: step_y,
            });
        }
    }

    fn emit_char_preserving_shift(&mut self, ch: char, out: &mut Vec<InputEvent>) -> bool {
        let Some((code, want_shift)) = map_char_to_key(ch) else {
            return false;
        };
        let toggled_shift = want_shift != self.shift_down;
        if toggled_shift {
            out.push(InputEvent::Key {
                code: KeyCode::ShiftLeft,
                pressed: want_shift,
            });
        }
        out.push(InputEvent::Key {
            code,
            pressed: true,
        });
        out.push(InputEvent::Key {
            code,
            pressed: false,
        });
        if toggled_shift {
            out.push(InputEvent::Key {
                code: KeyCode::ShiftLeft,
                pressed: self.shift_down,
            });
        }
        true
    }

    fn emit_text_preserving_shift(&mut self, text: &str, out: &mut Vec<InputEvent>) {
        for ch in text.chars() {
            let _ = self.emit_char_preserving_shift(ch, out);
        }
    }

    #[allow(dead_code)]
    pub fn collect_events(
        &mut self,
        ctx: &egui::Context,
        canvas_id: egui::Id,
        image_rect: egui::Rect,
        allow_keyboard: bool,
    ) -> Vec<InputEvent> {
        let (events, _) = self.collect_events_with_gestures(
            ctx,
            canvas_id,
            image_rect,
            image_rect,
            allow_keyboard,
            TouchPointerMode::LeftClick,
            false,
            egui::Modifiers::NONE,
            None,
        );
        events
    }

    /// Collect all mouse, touch, pinch-zoom/pan, and keyboard input events targeting the remote viewport.
    #[allow(clippy::too_many_arguments)]
    pub fn collect_events_with_gestures(
        &mut self,
        ctx: &egui::Context,
        canvas_id: egui::Id,
        viewport_rect: egui::Rect,
        image_rect: egui::Rect,
        allow_keyboard: bool,
        pointer_mode: TouchPointerMode,
        is_zoomed: bool,
        sticky_mods: egui::Modifiers,
        blocked_overlay_rect: Option<egui::Rect>,
    ) -> (Vec<InputEvent>, ViewportGesture) {
        let mut out = Vec::new();
        let mut gesture = ViewportGesture::default();
        let mut clicked_canvas = false;

        ctx.input(|input| {
            self.multi_touch_moved_this_frame = false;
            let has_sticky = sticky_mods.ctrl || sticky_mods.shift || sticky_mods.alt;
            let merge_mods = |base: egui::Modifiers| egui::Modifiers {
                alt: base.alt || sticky_mods.alt,
                ctrl: base.ctrl || sticky_mods.ctrl,
                shift: base.shift || sticky_mods.shift,
                mac_cmd: base.mac_cmd,
                command: base.command || sticky_mods.ctrl,
            };
            let frame_mods = merge_mods(input.modifiers);
            let has_touch_events = input
                .events
                .iter()
                .any(|e| matches!(e, egui::Event::Touch { .. }));

            if has_touch_events {
                self.last_touch_activity = Some(Instant::now());
            } else if !self.active_touches.is_empty() {
                // Evict phantom/stale TouchIds if Android dropped TouchPhase::End/Cancel
                // (e.g. during a system edge-back gesture or notification pull-down).
                let now = Instant::now();
                let all_pointer_up = !input.pointer.any_down()
                    && self
                        .last_touch_activity
                        .is_some_and(|t| t.elapsed() >= Duration::from_millis(350));
                if all_pointer_up {
                    if let Some(st) = self.single_touch.take() {
                        if st.left_button_down {
                            out.push(InputEvent::MouseButton {
                                button: MouseButton::Left,
                                pressed: false,
                            });
                        }
                    }
                    self.active_touches.clear();
                    self.multi_touch = None;
                } else {
                    self.active_touches
                        .retain(|_, (_, ts)| now.saturating_duration_since(*ts) < Duration::from_secs(4));
                    if self.active_touches.is_empty() {
                        if let Some(st) = self.single_touch.take() {
                            if st.left_button_down {
                                out.push(InputEvent::MouseButton {
                                    button: MouseButton::Left,
                                    pressed: false,
                                });
                            }
                        }
                        self.multi_touch = None;
                    }
                }
            }
            let suppress_synthetic_mouse = has_touch_events
                || !self.active_touches.is_empty()
                || self
                    .last_touch_activity
                    .is_some_and(|t| t.elapsed() < Duration::from_millis(450));

            let mut skip_text_indices: HashSet<usize> = HashSet::new();

            for (ev_idx, ev) in input.events.iter().enumerate() {
                match ev {
                    egui::Event::Touch {
                        id, phase, pos, ..
                    } => {
                        self.handle_touch_event(
                            *id,
                            *phase,
                            *pos,
                            viewport_rect,
                            image_rect,
                            pointer_mode,
                            is_zoomed,
                            blocked_overlay_rect,
                            &mut out,
                            &mut gesture,
                        );
                    }

                    // Trackpad pinch-zoom (macOS / Linux Wayland / Windows Precision Touchpad)
                    egui::Event::Zoom(factor) => {
                        if let Some(pos) = input.pointer.hover_pos() {
                            if viewport_rect.contains(pos) {
                                gesture.zoom_delta *= *factor;
                                gesture.zoom_pivot = Some(pos);
                            }
                        }
                    }

                    egui::Event::PointerMoved(pos) if !suppress_synthetic_mouse => {
                        if self.mouse_scroll_active {
                            if let Some(prev) = self.mouse_scroll_last {
                                let delta = *pos - prev;
                                self.mouse_scroll_last = Some(*pos);
                                if pointer_mode == TouchPointerMode::Pan && is_zoomed {
                                    gesture.pan_delta += delta;
                                } else {
                                    self.push_scroll_pixels(delta.x, delta.y, &mut out);
                                }
                            }
                            continue;
                        }
                        if viewport_rect.contains(*pos) && image_rect.contains(*pos) {
                            let (nx, ny) = Self::norm_pos(*pos, image_rect);
                            let should_send = match (self.last_mouse_pos, self.last_mouse_send) {
                                (Some((lx, ly)), Some(t)) => {
                                    ((nx - lx).abs() > 0.0004 || (ny - ly).abs() > 0.0004)
                                        && t.elapsed() >= Duration::from_millis(6)
                                }
                                _ => true,
                            };
                            if should_send {
                                self.last_mouse_pos = Some((nx, ny));
                                self.last_mouse_send = Some(Instant::now());
                                out.push(InputEvent::MouseMove { x: nx, y: ny });
                            }
                        }
                    }
                    egui::Event::PointerButton {
                        pos,
                        button,
                        pressed,
                        ..
                    } if !suppress_synthetic_mouse => {
                        let over_overlay = blocked_overlay_rect.is_some_and(|r| r.contains(*pos));
                        if *pressed && over_overlay {
                            continue;
                        }
                        let in_canvas = !over_overlay
                            && viewport_rect.contains(*pos)
                            && image_rect.contains(*pos);
                        if *button == egui::PointerButton::Primary {
                            if *pressed
                                && matches!(
                                    pointer_mode,
                                    TouchPointerMode::Scroll | TouchPointerMode::Pan
                                )
                                && in_canvas
                            {
                                clicked_canvas = true;
                                self.mouse_scroll_active = true;
                                self.mouse_scroll_last = Some(*pos);
                                continue;
                            }
                            if !*pressed && self.mouse_scroll_active {
                                self.mouse_scroll_active = false;
                                self.mouse_scroll_last = None;
                                continue;
                            }
                            if *pressed && pointer_mode == TouchPointerMode::RightClick && in_canvas
                            {
                                clicked_canvas = true;
                                self.mouse_right_pressed = true;
                                let (nx, ny) = Self::norm_pos(*pos, image_rect);
                                self.last_mouse_pos = Some((nx, ny));
                                out.push(InputEvent::MouseMove { x: nx, y: ny });
                                out.push(InputEvent::MouseButton {
                                    button: MouseButton::Right,
                                    pressed: true,
                                });
                                continue;
                            }
                            if !*pressed && self.mouse_right_pressed {
                                self.mouse_right_pressed = false;
                                out.push(InputEvent::MouseButton {
                                    button: MouseButton::Right,
                                    pressed: false,
                                });
                                continue;
                            }
                        }

                        if in_canvas || !*pressed {
                            if in_canvas {
                                if *pressed {
                                    clicked_canvas = true;
                                }
                                let (nx, ny) = Self::norm_pos(*pos, image_rect);
                                self.last_mouse_pos = Some((nx, ny));
                                out.push(InputEvent::MouseMove { x: nx, y: ny });
                            }
                            out.push(InputEvent::MouseButton {
                                button: map_mouse_button(*button),
                                pressed: *pressed,
                            });
                        }
                    }
                    egui::Event::MouseWheel { delta, unit, .. } => {
                        if let Some(pos) = input.pointer.hover_pos() {
                            if viewport_rect.contains(pos) && image_rect.contains(pos) {
                                let (dx, dy) = match unit {
                                    egui::MouseWheelUnit::Line => (delta.x, delta.y),
                                    egui::MouseWheelUnit::Point => (delta.x / 32.0, delta.y / 32.0),
                                    egui::MouseWheelUnit::Page => (delta.x * 3.0, delta.y * 3.0),
                                };
                                self.scroll_accum_x += dx;
                                self.scroll_accum_y += dy;
                                let step_x = self.scroll_accum_x.trunc();
                                let step_y = self.scroll_accum_y.trunc();
                                if step_x != 0.0 || step_y != 0.0 {
                                    self.scroll_accum_x -= step_x;
                                    self.scroll_accum_y -= step_y;
                                    out.push(InputEvent::MouseScroll {
                                        delta_x: step_x,
                                        delta_y: step_y,
                                    });
                                }
                            }
                        }
                    }
                    // `egui-winit` intercepts Ctrl+C / Ctrl+Shift+C / Ctrl+Insert and emits Event::Copy
                    egui::Event::Copy if allow_keyboard => {
                        if has_sticky {
                            gesture.consumed_sticky_modifiers = true;
                        }
                        self.sync_modifiers(frame_mods, &mut out);
                        if !self.ctrl_down {
                            self.ctrl_down = true;
                            out.push(InputEvent::Key {
                                code: KeyCode::ControlLeft,
                                pressed: true,
                            });
                        }
                        self.press_key(KeyCode::C, &mut out);
                    }
                    egui::Event::Cut if allow_keyboard => {
                        if has_sticky {
                            gesture.consumed_sticky_modifiers = true;
                        }
                        self.sync_modifiers(frame_mods, &mut out);
                        if self.ctrl_down {
                            self.press_key(KeyCode::X, &mut out);
                        } else if self.shift_down {
                            self.press_key(KeyCode::Delete, &mut out);
                        } else {
                            self.ctrl_down = true;
                            out.push(InputEvent::Key {
                                code: KeyCode::ControlLeft,
                                pressed: true,
                            });
                            self.press_key(KeyCode::X, &mut out);
                        }
                    }
                    egui::Event::Paste(_) if allow_keyboard => {
                        if has_sticky {
                            gesture.consumed_sticky_modifiers = true;
                        }
                        self.sync_modifiers(frame_mods, &mut out);
                        if self.ctrl_down {
                            self.press_key(KeyCode::V, &mut out);
                        } else if self.shift_down {
                            self.press_key(KeyCode::Insert, &mut out);
                        } else {
                            self.ctrl_down = true;
                            out.push(InputEvent::Key {
                                code: KeyCode::ControlLeft,
                                pressed: true,
                            });
                            self.press_key(KeyCode::V, &mut out);
                        }
                    }
                    egui::Event::Key {
                        key,
                        physical_key,
                        pressed,
                        modifiers,
                        ..
                    } if allow_keyboard => {
                        let eff_mods = merge_mods(*modifiers);
                        self.sync_modifiers(eff_mods, &mut out);
                        let effective_key = physical_key.unwrap_or(*key);
                        if let Some(code) = map_egui_key(effective_key) {
                            if *pressed {
                                if has_sticky {
                                    gesture.consumed_sticky_modifiers = true;
                                }
                                // Check if egui-winit paired this Key press with an Event::Text right after it.
                                // On Android keyboards (physical or soft), Shift may produce e.g. Event::Text("?")
                                // alongside Key(Slash, modifiers=NONE). When text shift differs from modifiers.shift
                                // (and Ctrl/Alt are not active), emit the exact shifted character from Event::Text!
                                let mut handled_via_text = false;
                                if !eff_mods.ctrl && !eff_mods.command && !eff_mods.alt {
                                    if let Some(egui::Event::Text(next_text)) =
                                        input.events.get(ev_idx + 1)
                                    {
                                        let mut chars = next_text.chars();
                                        if let (Some(ch), None) = (chars.next(), chars.next()) {
                                            if let Some((text_code, text_shifted)) =
                                                map_char_to_key(ch)
                                            {
                                                skip_text_indices.insert(ev_idx + 1);
                                                let layout_mismatch = cfg!(target_os = "android")
                                                    && text_code != code;
                                                if text_shifted != eff_mods.shift
                                                    || layout_mismatch
                                                {
                                                    if self.emit_char_preserving_shift(ch, &mut out)
                                                    {
                                                        self.text_handled_keys.insert(code);
                                                        handled_via_text = true;
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }

                                if !handled_via_text {
                                    let needs_implied_shift = !eff_mods.shift
                                        && !eff_mods.ctrl
                                        && !eff_mods.command
                                        && !eff_mods.alt
                                        && matches!(
                                            *key,
                                            egui::Key::Questionmark
                                                | egui::Key::Plus
                                                | egui::Key::Colon
                                                | egui::Key::Pipe
                                        );
                                    if needs_implied_shift {
                                        out.push(InputEvent::Key {
                                            code: KeyCode::ShiftLeft,
                                            pressed: true,
                                        });
                                        out.push(InputEvent::Key {
                                            code,
                                            pressed: true,
                                        });
                                        out.push(InputEvent::Key {
                                            code,
                                            pressed: false,
                                        });
                                        out.push(InputEvent::Key {
                                            code: KeyCode::ShiftLeft,
                                            pressed: false,
                                        });
                                        self.text_handled_keys.insert(code);
                                    } else {
                                        self.press_key(code, &mut out);
                                    }
                                }
                            } else if self.text_handled_keys.remove(&code) {
                                // Already emitted full press+release via text/implied-shift path.
                            } else {
                                let was_swallowed_shortcut = !self.pressed_keys.contains(&code)
                                    && matches!(
                                        (self.ctrl_down, self.shift_down, code),
                                        (
                                            true,
                                            _,
                                            KeyCode::V | KeyCode::C | KeyCode::X | KeyCode::Insert
                                        ) | (false, true, KeyCode::Insert | KeyCode::Delete)
                                    );
                                if was_swallowed_shortcut {
                                    self.press_key(code, &mut out);
                                }
                                self.release_key(code, &mut out);
                            }
                        }
                    }
                    egui::Event::Text(text)
                        if allow_keyboard
                            && cfg!(target_os = "android")
                            && !skip_text_indices.contains(&ev_idx) =>
                    {
                        self.sync_modifiers(frame_mods, &mut out);
                        if !self.ctrl_down && !self.alt_down {
                            if has_sticky {
                                gesture.consumed_sticky_modifiers = true;
                            }
                            self.emit_text_preserving_shift(text, &mut out);
                        }
                    }
                    _ => {}
                }
            }

            // Flush pending multi-touch movement ONCE per frame after all simultaneous
            // finger Move events have updated, avoiding false diagonal pinch triggers!
            if self.multi_touch_moved_this_frame && self.active_touches.len() >= 2 {
                self.flush_multi_touch_frame(is_zoomed, &mut out, &mut gesture);
                self.multi_touch_moved_this_frame = false;
            }

            // Long-press right-click detection (works in BOTH LeftClick AND Pan modes!)
            let supports_long_press = matches!(
                pointer_mode,
                TouchPointerMode::LeftClick | TouchPointerMode::Pan
            );
            if supports_long_press && self.multi_touch.is_none() {
                if let Some(st) = &mut self.single_touch {
                    let drift = st.last_pos.distance(st.start_pos);
                    if !st.dragging && !st.right_clicked && drift <= TOUCH_LONG_PRESS_TOLERANCE_PX {
                        let elapsed_ms = st.started_at.elapsed().as_millis() as u64;
                        if elapsed_ms >= TOUCH_LONG_PRESS_MS {
                            st.right_clicked = true;
                            self.last_tap = None;
                            let (nx, ny) = Self::norm_pos(st.last_pos, image_rect);
                            self.last_mouse_pos = Some((nx, ny));
                            out.push(InputEvent::MouseMove { x: nx, y: ny });
                            out.push(InputEvent::MouseButton {
                                button: MouseButton::Right,
                                pressed: true,
                            });
                            out.push(InputEvent::MouseButton {
                                button: MouseButton::Right,
                                pressed: false,
                            });
                            gesture.visual_feedback =
                                Some((st.last_pos, TouchVisualKind::RightClick));
                        } else {
                            gesture.pending_long_press = true;
                            if elapsed_ms >= TOUCH_LONG_PRESS_CHARGE_START_MS {
                                let frac = (elapsed_ms - TOUCH_LONG_PRESS_CHARGE_START_MS) as f32
                                    / (TOUCH_LONG_PRESS_MS - TOUCH_LONG_PRESS_CHARGE_START_MS)
                                        as f32;
                                gesture.long_press_charge =
                                    Some((st.last_pos, frac.clamp(0.0, 1.0)));
                            }
                        }
                    }
                }
            }

            if allow_keyboard {
                self.sync_modifiers(frame_mods, &mut out);
            }
        });

        if clicked_canvas && !cfg!(target_os = "android") {
            ctx.memory_mut(|m| m.request_focus(canvas_id));
        }

        (out, gesture)
    }

    fn active_two_finger_metrics(&self) -> Option<(egui::Pos2, f32)> {
        let mut pts = self.active_touches.values();
        let (&(p0, _), &(p1, _)) = (pts.next()?, pts.next()?);
        let center = egui::pos2((p0.x + p1.x) * 0.5, (p0.y + p1.y) * 0.5);
        let dist = p0.distance(p1).max(1.0);
        Some((center, dist))
    }

    fn flush_multi_touch_frame(
        &mut self,
        is_zoomed: bool,
        out: &mut Vec<InputEvent>,
        gesture: &mut ViewportGesture,
    ) {
        let Some((center, dist)) = self.active_two_finger_metrics() else {
            return;
        };
        let mut scroll_delta: Option<egui::Vec2> = None;
        if let Some(mt) = &mut self.multi_touch {
            let pan = center - mt.prev_center;
            let moved_from_start = center.distance(mt.start_center);
            mt.max_center_move = mt.max_center_move.max(moved_from_start);

            let dist_delta = (dist - mt.start_dist).abs();
            let total_ratio = if mt.start_dist > 18.0 {
                dist / mt.start_dist
            } else {
                1.0
            };
            let (pinch_px_thresh, pinch_ratio_thresh) = if mt.scroll_unlocked {
                (38.0_f32, 0.26_f32)
            } else {
                (PINCH_UNLOCK_DIST_PX, PINCH_UNLOCK_RATIO_DELTA)
            };
            if !mt.pinch_unlocked
                && dist_delta >= pinch_px_thresh
                && (total_ratio - 1.0).abs() >= pinch_ratio_thresh
            {
                mt.pinch_unlocked = true;
            }

            if mt.pinch_unlocked {
                if mt.prev_dist > 16.0 && dist > 16.0 {
                    let ratio = (dist / mt.prev_dist).clamp(0.5, 2.0);
                    gesture.zoom_delta *= ratio;
                    gesture.zoom_pivot = Some(center);
                }
                gesture.pan_delta += pan;
            } else if is_zoomed {
                // Smooth 2-finger pan across zoomed desktop without accidental zoom wobble
                gesture.pan_delta += pan;
            } else if mt.scroll_unlocked
                || (mt.max_center_move >= 10.0 && dist_delta < mt.max_center_move * 0.85)
            {
                // At 100% zoom, 2-finger parallel drag scrolls the remote page smoothly!
                mt.scroll_unlocked = true;
                scroll_delta = Some(pan);
            }

            mt.prev_center = center;
            mt.prev_dist = dist;
        }
        if let Some(sd) = scroll_delta {
            self.push_scroll_pixels(sd.x, sd.y, out);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_touch_event(
        &mut self,
        id: egui::TouchId,
        phase: egui::TouchPhase,
        pos: egui::Pos2,
        viewport_rect: egui::Rect,
        image_rect: egui::Rect,
        pointer_mode: TouchPointerMode,
        is_zoomed: bool,
        blocked_overlay_rect: Option<egui::Rect>,
        out: &mut Vec<InputEvent>,
        gesture: &mut ViewportGesture,
    ) {
        match phase {
            egui::TouchPhase::Start => {
                if !viewport_rect.contains(pos)
                    || blocked_overlay_rect.is_some_and(|r| r.contains(pos))
                {
                    return;
                }
                self.active_touches.insert(id, (pos, Instant::now()));

                if self.active_touches.len() == 1 && self.multi_touch.is_none() {
                    let snapped = self.last_tap.and_then(|(prev_pos, prev_norm, prev_btn, prev_t)| {
                        if prev_btn == MouseButton::Left
                            && prev_t.elapsed() <= Duration::from_millis(TOUCH_DOUBLE_TAP_MS)
                            && pos.distance(prev_pos) <= TOUCH_DOUBLE_TAP_RADIUS_PX
                        {
                            Some(prev_norm)
                        } else {
                            None
                        }
                    });
                    self.single_touch = Some(SingleTouchState {
                        id,
                        start_pos: pos,
                        last_pos: pos,
                        started_at: Instant::now(),
                        dragging: false,
                        left_button_down: false,
                        right_clicked: false,
                        is_second_tap_candidate: snapped.is_some(),
                        snapped_norm: snapped,
                    });
                } else if self.active_touches.len() >= 2 {
                    // Cancel any pending single-finger gesture cleanly (releasing mouse if dragging)
                    if let Some(st) = self.single_touch.take() {
                        if st.left_button_down {
                            out.push(InputEvent::MouseButton {
                                button: MouseButton::Left,
                                pressed: false,
                            });
                        }
                    }
                    self.last_tap = None;
                    let count = self.active_touches.len();
                    if let Some((center, dist)) = self.active_two_finger_metrics() {
                        match &mut self.multi_touch {
                            Some(mt) => {
                                mt.max_fingers = mt.max_fingers.max(count);
                                mt.prev_center = center;
                                mt.prev_dist = dist;
                            }
                            None => {
                                self.multi_touch = Some(MultiTouchTracker {
                                    max_fingers: count,
                                    started_at: Instant::now(),
                                    start_center: center,
                                    start_dist: dist,
                                    prev_center: center,
                                    prev_dist: dist,
                                    max_center_move: 0.0,
                                    pinch_unlocked: false,
                                    scroll_unlocked: false,
                                });
                            }
                        }
                    }
                }
            }

            egui::TouchPhase::Move => {
                if !self.active_touches.contains_key(&id) {
                    return;
                }
                self.active_touches.insert(id, (pos, Instant::now()));

                // Multi-touch active (2+ fingers): defer geometry evaluation until all fingers
                // in this frame have updated (or right before a finger lifts on End).
                if self.active_touches.len() >= 2 {
                    self.multi_touch_moved_this_frame = true;
                    return;
                }

                if self.multi_touch.is_some() {
                    return;
                }

                // Single-finger drag handling
                if let Some(st) = &mut self.single_touch {
                    if st.id != id {
                        return;
                    }
                    let delta = pos - st.last_pos;
                    st.last_pos = pos;
                    let moved_dist = pos.distance(st.start_pos);

                    // Top-edge swipe-down gesture -> reveal/toggle hidden HUD toolbar!
                    if !st.dragging
                        && !st.left_button_down
                        && st.start_pos.y <= viewport_rect.top() + 30.0
                        && (pos.y - st.start_pos.y) >= 42.0
                        && (pos.x - st.start_pos.x).abs() <= 64.0
                    {
                        st.dragging = true;
                        st.right_clicked = true; // suppress tap/click on release
                        gesture.toggle_hud = true;
                        return;
                    }

                    // Pure-gesture drag behavior (zero mode toggles needed!):
                    // - At 100% zoom (`!is_zoomed`): 1-finger drag = Left-Button Drag (select/move window)
                    // - When zoomed (`is_zoomed`): 1-finger drag = Smooth Pan; Double-Tap-and-Drag = Left-Button Drag!
                    let want_zoom_pan =
                        pointer_mode == TouchPointerMode::LeftClick && is_zoomed && !st.is_second_tap_candidate;
                    let want_left_drag = (pointer_mode == TouchPointerMode::LeftClick && !want_zoom_pan)
                        || (pointer_mode == TouchPointerMode::Pan && st.is_second_tap_candidate);

                    if want_zoom_pan {
                        if !st.dragging && !st.right_clicked && moved_dist > 10.0 {
                            st.dragging = true;
                            self.last_tap = None;
                        }
                        if st.dragging {
                            gesture.pan_delta += delta;
                        }
                    } else if want_left_drag {
                        if !st.dragging
                            && !st.right_clicked
                            && moved_dist > TOUCH_DRAG_THRESHOLD_PX
                        {
                            st.dragging = true;
                            st.left_button_down = true;
                            self.last_tap = None;
                            let (sx, sy) = st
                                .snapped_norm
                                .unwrap_or_else(|| Self::norm_pos(st.start_pos, image_rect));
                            let (nx, ny) = Self::norm_pos(pos, image_rect);
                            self.last_mouse_pos = Some((nx, ny));
                            self.last_mouse_send = Some(Instant::now());
                            out.push(InputEvent::MouseMove { x: sx, y: sy });
                            out.push(InputEvent::MouseButton {
                                button: MouseButton::Left,
                                pressed: true,
                            });
                            out.push(InputEvent::MouseMove { x: nx, y: ny });
                        } else if st.left_button_down {
                            let (nx, ny) = Self::norm_pos(pos, image_rect);
                            let should_send = match (self.last_mouse_pos, self.last_mouse_send) {
                                (Some((lx, ly)), Some(t)) => {
                                    ((nx - lx).abs() > 0.0004 || (ny - ly).abs() > 0.0004)
                                        && t.elapsed() >= Duration::from_millis(8)
                                }
                                _ => true,
                            };
                            if should_send {
                                self.last_mouse_pos = Some((nx, ny));
                                self.last_mouse_send = Some(Instant::now());
                                out.push(InputEvent::MouseMove { x: nx, y: ny });
                            }
                        }
                    } else if pointer_mode == TouchPointerMode::Pan {
                        if !st.dragging && !st.right_clicked && moved_dist > 12.0 {
                            st.dragging = true;
                            self.last_tap = None;
                        }
                        if st.dragging {
                            if is_zoomed {
                                gesture.pan_delta += delta;
                            } else {
                                self.push_scroll_pixels(delta.x, delta.y, out);
                            }
                        }
                    } else if pointer_mode == TouchPointerMode::Scroll {
                        if !st.dragging && moved_dist > 8.0 {
                            st.dragging = true;
                            self.last_tap = None;
                        }
                        if st.dragging {
                            self.push_scroll_pixels(delta.x, delta.y, out);
                        }
                    }
                }
            }

            egui::TouchPhase::End | egui::TouchPhase::Cancel => {
                // Flush any accumulated 2-finger movement before removing the lifting finger
                if self.multi_touch_moved_this_frame && self.active_touches.len() >= 2 {
                    self.flush_multi_touch_frame(is_zoomed, out, gesture);
                    self.multi_touch_moved_this_frame = false;
                }

                if self.active_touches.remove(&id).is_none() {
                    return;
                }

                // Multi-touch completion check when ALL fingers lift
                if let Some(mt) = &self.multi_touch {
                    if self.active_touches.is_empty() {
                        if phase == egui::TouchPhase::End {
                            let elapsed_ms = mt.started_at.elapsed().as_millis() as u64;
                            if mt.max_fingers == 2
                                && !mt.pinch_unlocked
                                && !mt.scroll_unlocked
                                && elapsed_ms <= TWO_FINGER_TAP_MAX_MS
                                && mt.max_center_move <= TWO_FINGER_TAP_MAX_MOVE_PX
                            {
                                // 2-finger quick tap -> Instant Right Click at midpoint!
                                let (nx, ny) = Self::norm_pos(mt.start_center, image_rect);
                                self.last_mouse_pos = Some((nx, ny));
                                out.push(InputEvent::MouseMove { x: nx, y: ny });
                                out.push(InputEvent::MouseButton {
                                    button: MouseButton::Right,
                                    pressed: true,
                                });
                                out.push(InputEvent::MouseButton {
                                    button: MouseButton::Right,
                                    pressed: false,
                                });
                                gesture.visual_feedback =
                                    Some((mt.start_center, TouchVisualKind::RightClick));
                            } else if mt.max_fingers == 3
                                && !mt.pinch_unlocked
                                && elapsed_ms <= THREE_FINGER_TAP_MAX_MS
                                && mt.max_center_move <= 26.0
                            {
                                // 3-finger quick tap -> Toggle Quick-Type Keyboard!
                                gesture.toggle_keyboard = true;
                            } else if mt.max_fingers >= 4
                                && !mt.pinch_unlocked
                                && elapsed_ms <= THREE_FINGER_TAP_MAX_MS
                                && mt.max_center_move <= 32.0
                            {
                                // 4-finger quick tap -> Toggle hidden HUD toolbar!
                                gesture.toggle_hud = true;
                            }
                        }
                        self.multi_touch = None;
                    }
                    return;
                }

                if let Some(st) = self.single_touch.take() {
                    if st.id == id {
                        if phase == egui::TouchPhase::Cancel {
                            if st.left_button_down {
                                out.push(InputEvent::MouseButton {
                                    button: MouseButton::Left,
                                    pressed: false,
                                });
                            }
                        } else if st.left_button_down {
                            let (nx, ny) = Self::norm_pos(pos, image_rect);
                            self.last_mouse_pos = Some((nx, ny));
                            out.push(InputEvent::MouseMove { x: nx, y: ny });
                            out.push(InputEvent::MouseButton {
                                button: MouseButton::Left,
                                pressed: false,
                            });
                        } else if !st.dragging && !st.right_clicked {
                            let btn = if pointer_mode == TouchPointerMode::RightClick {
                                MouseButton::Right
                            } else {
                                MouseButton::Left
                            };
                            let now = Instant::now();
                            let snapped =
                                self.last_tap.and_then(|(prev_pos, prev_norm, prev_btn, prev_t)| {
                                    if prev_btn == btn
                                        && prev_t.elapsed()
                                            <= Duration::from_millis(TOUCH_DOUBLE_TAP_MS)
                                        && pos.distance(prev_pos) <= TOUCH_DOUBLE_TAP_RADIUS_PX
                                    {
                                        Some((prev_pos, prev_norm))
                                    } else {
                                        None
                                    }
                                });

                            if let Some((prev_pos, (nx, ny))) = snapped {
                                // Snapped double/triple tap: exact same remote pixel, zero drift!
                                self.last_mouse_pos = Some((nx, ny));
                                self.last_tap = Some((prev_pos, (nx, ny), btn, now));
                                gesture.visual_feedback = Some((
                                    prev_pos,
                                    if btn == MouseButton::Right {
                                        TouchVisualKind::RightClick
                                    } else {
                                        TouchVisualKind::DoubleTap
                                    },
                                ));
                            } else {
                                let (nx, ny) = Self::norm_pos(pos, image_rect);
                                self.last_mouse_pos = Some((nx, ny));
                                self.last_tap = Some((pos, (nx, ny), btn, now));
                                out.push(InputEvent::MouseMove { x: nx, y: ny });
                                gesture.visual_feedback = Some((
                                    pos,
                                    if btn == MouseButton::Right {
                                        TouchVisualKind::RightClick
                                    } else {
                                        TouchVisualKind::Tap
                                    },
                                ));
                            }

                            out.push(InputEvent::MouseButton {
                                button: btn,
                                pressed: true,
                            });
                            out.push(InputEvent::MouseButton {
                                button: btn,
                                pressed: false,
                            });
                        }
                    } else {
                        self.single_touch = Some(st);
                    }
                }
            }
        }
    }

    pub fn make_shortcut_events(keys: &[KeyCode]) -> Vec<InputEvent> {
        let mut events = Vec::with_capacity(keys.len() * 2);
        for &k in keys {
            events.push(InputEvent::Key {
                code: k,
                pressed: true,
            });
        }
        for &k in keys.iter().rev() {
            events.push(InputEvent::Key {
                code: k,
                pressed: false,
            });
        }
        events
    }

    pub fn text_to_input_events(text: &str) -> Vec<InputEvent> {
        let mut events = Vec::new();
        for ch in text.chars() {
            if let Some((code, shifted)) = map_char_to_key(ch) {
                if shifted {
                    events.push(InputEvent::Key {
                        code: KeyCode::ShiftLeft,
                        pressed: true,
                    });
                }
                events.push(InputEvent::Key {
                    code,
                    pressed: true,
                });
                events.push(InputEvent::Key {
                    code,
                    pressed: false,
                });
                if shifted {
                    events.push(InputEvent::Key {
                        code: KeyCode::ShiftLeft,
                        pressed: false,
                    });
                }
            }
        }
        events
    }
}

fn map_char_to_key(ch: char) -> Option<(KeyCode, bool)> {
    let pair = match ch {
        'a'..='z' => (
            match ch {
                'a' => KeyCode::A,
                'b' => KeyCode::B,
                'c' => KeyCode::C,
                'd' => KeyCode::D,
                'e' => KeyCode::E,
                'f' => KeyCode::F,
                'g' => KeyCode::G,
                'h' => KeyCode::H,
                'i' => KeyCode::I,
                'j' => KeyCode::J,
                'k' => KeyCode::K,
                'l' => KeyCode::L,
                'm' => KeyCode::M,
                'n' => KeyCode::N,
                'o' => KeyCode::O,
                'p' => KeyCode::P,
                'q' => KeyCode::Q,
                'r' => KeyCode::R,
                's' => KeyCode::S,
                't' => KeyCode::T,
                'u' => KeyCode::U,
                'v' => KeyCode::V,
                'w' => KeyCode::W,
                'x' => KeyCode::X,
                'y' => KeyCode::Y,
                'z' => KeyCode::Z,
                _ => unreachable!(),
            },
            false,
        ),
        'A'..='Z' => {
            let (k, _) = map_char_to_key(ch.to_ascii_lowercase())?;
            (k, true)
        }
        '0' => (KeyCode::Digit0, false),
        '1' => (KeyCode::Digit1, false),
        '2' => (KeyCode::Digit2, false),
        '3' => (KeyCode::Digit3, false),
        '4' => (KeyCode::Digit4, false),
        '5' => (KeyCode::Digit5, false),
        '6' => (KeyCode::Digit6, false),
        '7' => (KeyCode::Digit7, false),
        '8' => (KeyCode::Digit8, false),
        '9' => (KeyCode::Digit9, false),
        ')' => (KeyCode::Digit0, true),
        '!' => (KeyCode::Digit1, true),
        '@' => (KeyCode::Digit2, true),
        '#' => (KeyCode::Digit3, true),
        '$' => (KeyCode::Digit4, true),
        '%' => (KeyCode::Digit5, true),
        '^' => (KeyCode::Digit6, true),
        '&' => (KeyCode::Digit7, true),
        '*' => (KeyCode::Digit8, true),
        '(' => (KeyCode::Digit9, true),
        ' ' => (KeyCode::Space, false),
        '\n' | '\r' => (KeyCode::Enter, false),
        '\t' => (KeyCode::Tab, false),
        '-' => (KeyCode::Minus, false),
        '_' => (KeyCode::Minus, true),
        '=' => (KeyCode::Equal, false),
        '+' => (KeyCode::Equal, true),
        '[' => (KeyCode::BracketLeft, false),
        '{' => (KeyCode::BracketLeft, true),
        ']' => (KeyCode::BracketRight, false),
        '}' => (KeyCode::BracketRight, true),
        '\\' => (KeyCode::Backslash, false),
        '|' => (KeyCode::Backslash, true),
        ';' => (KeyCode::Semicolon, false),
        ':' => (KeyCode::Semicolon, true),
        '\'' => (KeyCode::Quote, false),
        '"' => (KeyCode::Quote, true),
        '`' => (KeyCode::Backquote, false),
        '~' => (KeyCode::Backquote, true),
        ',' => (KeyCode::Comma, false),
        '<' => (KeyCode::Comma, true),
        '.' => (KeyCode::Period, false),
        '>' => (KeyCode::Period, true),
        '/' => (KeyCode::Slash, false),
        '?' => (KeyCode::Slash, true),
        _ => return None,
    };
    Some(pair)
}

fn map_mouse_button(btn: egui::PointerButton) -> MouseButton {
    match btn {
        egui::PointerButton::Primary => MouseButton::Left,
        egui::PointerButton::Secondary => MouseButton::Right,
        egui::PointerButton::Middle => MouseButton::Middle,
        egui::PointerButton::Extra1 => MouseButton::Back,
        egui::PointerButton::Extra2 => MouseButton::Forward,
    }
}

fn map_egui_key(key: egui::Key) -> Option<KeyCode> {
    use egui::Key as K;
    let code = match key {
        K::A => KeyCode::A,
        K::B => KeyCode::B,
        K::C => KeyCode::C,
        K::D => KeyCode::D,
        K::E => KeyCode::E,
        K::F => KeyCode::F,
        K::G => KeyCode::G,
        K::H => KeyCode::H,
        K::I => KeyCode::I,
        K::J => KeyCode::J,
        K::K => KeyCode::K,
        K::L => KeyCode::L,
        K::M => KeyCode::M,
        K::N => KeyCode::N,
        K::O => KeyCode::O,
        K::P => KeyCode::P,
        K::Q => KeyCode::Q,
        K::R => KeyCode::R,
        K::S => KeyCode::S,
        K::T => KeyCode::T,
        K::U => KeyCode::U,
        K::V => KeyCode::V,
        K::W => KeyCode::W,
        K::X => KeyCode::X,
        K::Y => KeyCode::Y,
        K::Z => KeyCode::Z,

        K::Num0 => KeyCode::Digit0,
        K::Num1 => KeyCode::Digit1,
        K::Num2 => KeyCode::Digit2,
        K::Num3 => KeyCode::Digit3,
        K::Num4 => KeyCode::Digit4,
        K::Num5 => KeyCode::Digit5,
        K::Num6 => KeyCode::Digit6,
        K::Num7 => KeyCode::Digit7,
        K::Num8 => KeyCode::Digit8,
        K::Num9 => KeyCode::Digit9,

        K::F1 => KeyCode::F1,
        K::F2 => KeyCode::F2,
        K::F3 => KeyCode::F3,
        K::F4 => KeyCode::F4,
        K::F5 => KeyCode::F5,
        K::F6 => KeyCode::F6,
        K::F7 => KeyCode::F7,
        K::F8 => KeyCode::F8,
        K::F9 => KeyCode::F9,
        K::F10 => KeyCode::F10,
        K::F11 => KeyCode::F11,
        K::F12 => KeyCode::F12,

        K::ArrowUp => KeyCode::ArrowUp,
        K::ArrowDown => KeyCode::ArrowDown,
        K::ArrowLeft => KeyCode::ArrowLeft,
        K::ArrowRight => KeyCode::ArrowRight,
        K::Home => KeyCode::Home,
        K::End => KeyCode::End,
        K::PageUp => KeyCode::PageUp,
        K::PageDown => KeyCode::PageDown,
        K::Insert => KeyCode::Insert,
        K::Delete => KeyCode::Delete,

        K::Enter => KeyCode::Enter,
        K::Escape => KeyCode::Escape,
        K::Backspace => KeyCode::Backspace,
        K::Tab => KeyCode::Tab,
        K::Space => KeyCode::Space,

        K::Minus => KeyCode::Minus,
        K::Equals | K::Plus => KeyCode::Equal,
        K::OpenBracket => KeyCode::BracketLeft,
        K::CloseBracket => KeyCode::BracketRight,
        K::Backslash | K::Pipe => KeyCode::Backslash,
        K::Semicolon | K::Colon => KeyCode::Semicolon,
        K::Quote => KeyCode::Quote,
        K::Backtick => KeyCode::Backquote,
        K::Comma => KeyCode::Comma,
        K::Period => KeyCode::Period,
        K::Slash | K::Questionmark => KeyCode::Slash,
        _ => return None,
    };
    Some(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_frame(
        translator: &mut InputTranslator,
        ctx: &egui::Context,
        modifiers: egui::Modifiers,
        events: Vec<egui::Event>,
    ) -> Vec<InputEvent> {
        let canvas_id = egui::Id::new("cfrd_remote_canvas");
        let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1280.0, 720.0));
        let raw = egui::RawInput {
            modifiers,
            events,
            focused: true,
            ..Default::default()
        };
        let mut collected = Vec::new();
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = ui.interact(rect, canvas_id, egui::Sense::click());
            });
            ctx.memory_mut(|m| {
                if m.focused().is_none() {
                    m.request_focus(canvas_id);
                }
                m.set_focus_lock_filter(
                    canvas_id,
                    egui::EventFilter {
                        tab: true,
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        escape: true,
                    },
                );
            });
            collected = translator.collect_events(ctx, canvas_id, rect, true);
        });
        collected
    }

    #[test]
    fn tab_and_arrows_forward_without_stealing_toolbar_focus() {
        let ctx = egui::Context::default();
        let mut tr = InputTranslator::default();
        let canvas_id = egui::Id::new("cfrd_remote_canvas");

        let _ = run_frame(&mut tr, &ctx, egui::Modifiers::NONE, vec![]);
        let _ = run_frame(&mut tr, &ctx, egui::Modifiers::NONE, vec![]);
        assert_eq!(ctx.memory(|m| m.focused()), Some(canvas_id));

        let raw = egui::RawInput {
            focused: true,
            events: vec![
                egui::Event::Key {
                    key: egui::Key::Tab,
                    physical_key: Some(egui::Key::Tab),
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::Key {
                    key: egui::Key::Tab,
                    physical_key: Some(egui::Key::Tab),
                    pressed: false,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        };
        let mut collected = Vec::new();
        let _ = ctx.run(raw, |ctx| {
            egui::TopBottomPanel::top("tb").show(ctx, |ui| {
                let _ = ui.button("Toolbar Button");
            });
            let rect = egui::Rect::from_min_size(egui::pos2(0.0, 30.0), egui::vec2(1280.0, 690.0));
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = ui.interact(rect, canvas_id, egui::Sense::click());
            });
            ctx.memory_mut(|m| {
                m.set_focus_lock_filter(
                    canvas_id,
                    egui::EventFilter {
                        tab: true,
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        escape: true,
                    },
                );
            });
            collected = tr.collect_events(ctx, canvas_id, rect, true);
        });

        assert_eq!(ctx.memory(|m| m.focused()), Some(canvas_id));
        assert_eq!(
            collected,
            vec![
                InputEvent::Key {
                    code: KeyCode::Tab,
                    pressed: true
                },
                InputEvent::Key {
                    code: KeyCode::Tab,
                    pressed: false
                },
            ]
        );
    }

    #[test]
    fn forwards_ctrl_c_and_ctrl_v_even_with_empty_windows_clipboard() {
        let ctx = egui::Context::default();
        let mut tr = InputTranslator::default();
        let ctrl = egui::Modifiers {
            ctrl: true,
            command: true,
            ..Default::default()
        };

        let ev1 = run_frame(&mut tr, &ctx, ctrl, vec![egui::Event::Copy]);
        assert_eq!(
            ev1,
            vec![
                InputEvent::Key {
                    code: KeyCode::ControlLeft,
                    pressed: true
                },
                InputEvent::Key {
                    code: KeyCode::C,
                    pressed: true
                },
            ]
        );
        let ev2 = run_frame(
            &mut tr,
            &ctx,
            ctrl,
            vec![egui::Event::Key {
                key: egui::Key::C,
                physical_key: Some(egui::Key::C),
                pressed: false,
                repeat: false,
                modifiers: ctrl,
            }],
        );
        assert_eq!(
            ev2,
            vec![InputEvent::Key {
                code: KeyCode::C,
                pressed: false
            }]
        );

        let ev3 = run_frame(
            &mut tr,
            &ctx,
            ctrl,
            vec![egui::Event::Key {
                key: egui::Key::V,
                physical_key: Some(egui::Key::V),
                pressed: false,
                repeat: false,
                modifiers: ctrl,
            }],
        );
        assert_eq!(
            ev3,
            vec![
                InputEvent::Key {
                    code: KeyCode::V,
                    pressed: true
                },
                InputEvent::Key {
                    code: KeyCode::V,
                    pressed: false
                },
            ]
        );

        let ev4 = run_frame(
            &mut tr,
            &ctx,
            ctrl,
            vec![egui::Event::Paste("hello".into())],
        );
        assert_eq!(
            ev4,
            vec![InputEvent::Key {
                code: KeyCode::V,
                pressed: true
            }]
        );
    }

    #[test]
    fn touch_gestures_cover_tap_pinch_two_finger_right_click_scroll_and_three_finger_keyboard() {
        let ctx = egui::Context::default();
        let mut tr = InputTranslator::default();
        let canvas_id = egui::Id::new("cfrd_remote_canvas");
        let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1000.0, 500.0));
        let dev = egui::TouchDeviceId(1);

        // 1. Direct tap + duplicate synthetic mouse -> exactly 1 left click
        let tap_raw = egui::RawInput {
            focused: true,
            events: vec![
                egui::Event::Touch {
                    device_id: dev,
                    id: egui::TouchId(1),
                    phase: egui::TouchPhase::Start,
                    pos: egui::pos2(500.0, 250.0),
                    force: None,
                },
                egui::Event::PointerButton {
                    pos: egui::pos2(500.0, 250.0),
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::Touch {
                    device_id: dev,
                    id: egui::TouchId(1),
                    phase: egui::TouchPhase::End,
                    pos: egui::pos2(500.0, 250.0),
                    force: None,
                },
                egui::Event::PointerButton {
                    pos: egui::pos2(500.0, 250.0),
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        };
        let mut tap_events = Vec::new();
        let _ = ctx.run(tap_raw, |ctx| {
            let (ev, _) = tr.collect_events_with_gestures(
                ctx,
                canvas_id,
                rect,
                rect,
                true,
                TouchPointerMode::LeftClick,
                false,
                egui::Modifiers::NONE,
                None,
            );
            tap_events = ev;
        });
        assert_eq!(
            tap_events,
            vec![
                InputEvent::MouseMove { x: 0.5, y: 0.5 },
                InputEvent::MouseButton {
                    button: MouseButton::Left,
                    pressed: true
                },
                InputEvent::MouseButton {
                    button: MouseButton::Left,
                    pressed: false
                },
            ]
        );

        // 2. Two-finger quick tap -> instant Right Click at midpoint
        let two_tap = egui::RawInput {
            focused: true,
            events: vec![
                egui::Event::Touch {
                    device_id: dev,
                    id: egui::TouchId(2),
                    phase: egui::TouchPhase::Start,
                    pos: egui::pos2(480.0, 250.0),
                    force: None,
                },
                egui::Event::Touch {
                    device_id: dev,
                    id: egui::TouchId(3),
                    phase: egui::TouchPhase::Start,
                    pos: egui::pos2(520.0, 250.0),
                    force: None,
                },
                egui::Event::Touch {
                    device_id: dev,
                    id: egui::TouchId(2),
                    phase: egui::TouchPhase::End,
                    pos: egui::pos2(480.0, 250.0),
                    force: None,
                },
                egui::Event::Touch {
                    device_id: dev,
                    id: egui::TouchId(3),
                    phase: egui::TouchPhase::End,
                    pos: egui::pos2(520.0, 250.0),
                    force: None,
                },
            ],
            ..Default::default()
        };
        let mut right_ev = Vec::new();
        let _ = ctx.run(two_tap, |ctx| {
            let (ev, _) = tr.collect_events_with_gestures(
                ctx,
                canvas_id,
                rect,
                rect,
                true,
                TouchPointerMode::LeftClick,
                false,
                egui::Modifiers::NONE,
                None,
            );
            right_ev = ev;
        });
        assert_eq!(
            right_ev,
            vec![
                InputEvent::MouseMove { x: 0.5, y: 0.5 },
                InputEvent::MouseButton {
                    button: MouseButton::Right,
                    pressed: true
                },
                InputEvent::MouseButton {
                    button: MouseButton::Right,
                    pressed: false
                },
            ]
        );

        // 3. Two-finger pinch out (100px -> 200px) -> ~2.0x zoom, zero clicks
        let pinch_raw = egui::RawInput {
            focused: true,
            events: vec![
                egui::Event::Touch {
                    device_id: dev,
                    id: egui::TouchId(10),
                    phase: egui::TouchPhase::Start,
                    pos: egui::pos2(450.0, 250.0),
                    force: None,
                },
                egui::Event::Touch {
                    device_id: dev,
                    id: egui::TouchId(11),
                    phase: egui::TouchPhase::Start,
                    pos: egui::pos2(550.0, 250.0),
                    force: None,
                },
                egui::Event::Touch {
                    device_id: dev,
                    id: egui::TouchId(10),
                    phase: egui::TouchPhase::Move,
                    pos: egui::pos2(400.0, 250.0),
                    force: None,
                },
                egui::Event::Touch {
                    device_id: dev,
                    id: egui::TouchId(11),
                    phase: egui::TouchPhase::Move,
                    pos: egui::pos2(600.0, 250.0),
                    force: None,
                },
                egui::Event::Touch {
                    device_id: dev,
                    id: egui::TouchId(10),
                    phase: egui::TouchPhase::End,
                    pos: egui::pos2(400.0, 250.0),
                    force: None,
                },
                egui::Event::Touch {
                    device_id: dev,
                    id: egui::TouchId(11),
                    phase: egui::TouchPhase::End,
                    pos: egui::pos2(600.0, 250.0),
                    force: None,
                },
            ],
            ..Default::default()
        };
        let mut pinch_events = Vec::new();
        let mut pinch_gesture = ViewportGesture::default();
        let _ = ctx.run(pinch_raw, |ctx| {
            let (ev, g) = tr.collect_events_with_gestures(
                ctx,
                canvas_id,
                rect,
                rect,
                true,
                TouchPointerMode::LeftClick,
                false,
                egui::Modifiers::NONE,
                None,
            );
            pinch_events = ev;
            pinch_gesture = g;
        });
        assert!(pinch_events.is_empty());
        assert!((pinch_gesture.zoom_delta - 2.0).abs() < 0.05);

        // 4. Two-finger vertical drag at 100% zoom -> MouseScroll!
        let scroll_raw = egui::RawInput {
            focused: true,
            events: vec![
                egui::Event::Touch {
                    device_id: dev,
                    id: egui::TouchId(20),
                    phase: egui::TouchPhase::Start,
                    pos: egui::pos2(450.0, 200.0),
                    force: None,
                },
                egui::Event::Touch {
                    device_id: dev,
                    id: egui::TouchId(21),
                    phase: egui::TouchPhase::Start,
                    pos: egui::pos2(550.0, 200.0),
                    force: None,
                },
                egui::Event::Touch {
                    device_id: dev,
                    id: egui::TouchId(20),
                    phase: egui::TouchPhase::Move,
                    pos: egui::pos2(450.0, 260.0),
                    force: None,
                },
                egui::Event::Touch {
                    device_id: dev,
                    id: egui::TouchId(21),
                    phase: egui::TouchPhase::Move,
                    pos: egui::pos2(550.0, 260.0),
                    force: None,
                },
                egui::Event::Touch {
                    device_id: dev,
                    id: egui::TouchId(20),
                    phase: egui::TouchPhase::End,
                    pos: egui::pos2(450.0, 260.0),
                    force: None,
                },
                egui::Event::Touch {
                    device_id: dev,
                    id: egui::TouchId(21),
                    phase: egui::TouchPhase::End,
                    pos: egui::pos2(550.0, 260.0),
                    force: None,
                },
            ],
            ..Default::default()
        };
        let mut scroll_ev = Vec::new();
        let _ = ctx.run(scroll_raw, |ctx| {
            let (ev, _) = tr.collect_events_with_gestures(
                ctx,
                canvas_id,
                rect,
                rect,
                true,
                TouchPointerMode::LeftClick,
                false,
                egui::Modifiers::NONE,
                None,
            );
            scroll_ev = ev;
        });
        assert!(scroll_ev
            .iter()
            .any(|e| matches!(e, InputEvent::MouseScroll { delta_y, .. } if *delta_y > 0.0)));

        // 5. Three-finger quick tap -> toggle_keyboard = true!
        let three_tap = egui::RawInput {
            focused: true,
            events: vec![
                egui::Event::Touch {
                    device_id: dev,
                    id: egui::TouchId(30),
                    phase: egui::TouchPhase::Start,
                    pos: egui::pos2(460.0, 250.0),
                    force: None,
                },
                egui::Event::Touch {
                    device_id: dev,
                    id: egui::TouchId(31),
                    phase: egui::TouchPhase::Start,
                    pos: egui::pos2(500.0, 250.0),
                    force: None,
                },
                egui::Event::Touch {
                    device_id: dev,
                    id: egui::TouchId(32),
                    phase: egui::TouchPhase::Start,
                    pos: egui::pos2(540.0, 250.0),
                    force: None,
                },
                egui::Event::Touch {
                    device_id: dev,
                    id: egui::TouchId(30),
                    phase: egui::TouchPhase::End,
                    pos: egui::pos2(460.0, 250.0),
                    force: None,
                },
                egui::Event::Touch {
                    device_id: dev,
                    id: egui::TouchId(31),
                    phase: egui::TouchPhase::End,
                    pos: egui::pos2(500.0, 250.0),
                    force: None,
                },
                egui::Event::Touch {
                    device_id: dev,
                    id: egui::TouchId(32),
                    phase: egui::TouchPhase::End,
                    pos: egui::pos2(540.0, 250.0),
                    force: None,
                },
            ],
            ..Default::default()
        };
        let mut kb_toggled = false;
        let _ = ctx.run(three_tap, |ctx| {
            let (_, g) = tr.collect_events_with_gestures(
                ctx,
                canvas_id,
                rect,
                rect,
                true,
                TouchPointerMode::LeftClick,
                false,
                egui::Modifiers::NONE,
                None,
            );
            kb_toggled = g.toggle_keyboard;
        });
        assert!(kb_toggled);
    }

    #[test]
    fn double_tap_snaps_coordinates_within_radius_for_reliable_double_click() {
        let ctx = egui::Context::default();
        let mut tr = InputTranslator::default();
        let canvas_id = egui::Id::new("cfrd_remote_canvas");
        let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(360.0, 202.5));
        let dev = egui::TouchDeviceId(1);

        let tap1 = egui::RawInput {
            focused: true,
            events: vec![
                egui::Event::Touch {
                    device_id: dev,
                    id: egui::TouchId(1),
                    phase: egui::TouchPhase::Start,
                    pos: egui::pos2(180.0, 101.25),
                    force: None,
                },
                egui::Event::Touch {
                    device_id: dev,
                    id: egui::TouchId(1),
                    phase: egui::TouchPhase::End,
                    pos: egui::pos2(180.0, 101.25),
                    force: None,
                },
            ],
            ..Default::default()
        };
        let mut ev1 = Vec::new();
        let _ = ctx.run(tap1, |ctx| {
            let (ev, _) = tr.collect_events_with_gestures(
                ctx,
                canvas_id,
                rect,
                rect,
                true,
                TouchPointerMode::LeftClick,
                false,
                egui::Modifiers::NONE,
                None,
            );
            ev1 = ev;
        });
        assert_eq!(
            ev1,
            vec![
                InputEvent::MouseMove { x: 0.5, y: 0.5 },
                InputEvent::MouseButton {
                    button: MouseButton::Left,
                    pressed: true,
                },
                InputEvent::MouseButton {
                    button: MouseButton::Left,
                    pressed: false,
                },
            ]
        );

        // Tap 2 drifts 18 screen px away -> snaps to exact Tap 1 pixel!
        let tap2 = egui::RawInput {
            focused: true,
            events: vec![
                egui::Event::Touch {
                    device_id: dev,
                    id: egui::TouchId(2),
                    phase: egui::TouchPhase::Start,
                    pos: egui::pos2(195.0, 110.0),
                    force: None,
                },
                egui::Event::Touch {
                    device_id: dev,
                    id: egui::TouchId(2),
                    phase: egui::TouchPhase::End,
                    pos: egui::pos2(195.0, 110.0),
                    force: None,
                },
            ],
            ..Default::default()
        };
        let mut ev2 = Vec::new();
        let mut g2 = ViewportGesture::default();
        let _ = ctx.run(tap2, |ctx| {
            let (ev, g) = tr.collect_events_with_gestures(
                ctx,
                canvas_id,
                rect,
                rect,
                true,
                TouchPointerMode::LeftClick,
                false,
                egui::Modifiers::NONE,
                None,
            );
            ev2 = ev;
            g2 = g;
        });
        assert_eq!(
            ev2,
            vec![
                InputEvent::MouseButton {
                    button: MouseButton::Left,
                    pressed: true,
                },
                InputEvent::MouseButton {
                    button: MouseButton::Left,
                    pressed: false,
                },
            ]
        );
        assert!(matches!(
            g2.visual_feedback,
            Some((_, TouchVisualKind::DoubleTap))
        ));
    }

    #[test]
    fn android_shifted_question_mark_and_sticky_modifiers_work() {
        let ctx = egui::Context::default();
        let mut tr = InputTranslator::default();
        let canvas_id = egui::Id::new("cfrd_remote_canvas");
        let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1280.0, 720.0));

        // 1. Soft/tablet keyboard sends Questionmark/Slash with modifiers=NONE + Event::Text("?")
        let q_press = egui::RawInput {
            focused: true,
            modifiers: egui::Modifiers::NONE,
            events: vec![
                egui::Event::Key {
                    key: egui::Key::Questionmark,
                    physical_key: Some(egui::Key::Slash),
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::Text("?".into()),
                egui::Event::Key {
                    key: egui::Key::Questionmark,
                    physical_key: Some(egui::Key::Slash),
                    pressed: false,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        };
        let mut q_ev = Vec::new();
        let _ = ctx.run(q_press, |ctx| {
            let (ev, _) = tr.collect_events_with_gestures(
                ctx,
                canvas_id,
                rect,
                rect,
                true,
                TouchPointerMode::LeftClick,
                false,
                egui::Modifiers::NONE,
                None,
            );
            q_ev = ev;
        });
        assert_eq!(
            q_ev,
            vec![
                InputEvent::Key { code: KeyCode::ShiftLeft, pressed: true },
                InputEvent::Key { code: KeyCode::Slash, pressed: true },
                InputEvent::Key { code: KeyCode::Slash, pressed: false },
                InputEvent::Key { code: KeyCode::ShiftLeft, pressed: false },
            ]
        );

        // 2. Physical Shift held + Slash pressed -> Shift stays held, Slash pressed cleanly
        let shift_mods = egui::Modifiers {
            shift: true,
            ..Default::default()
        };
        let phys_q = egui::RawInput {
            focused: true,
            modifiers: shift_mods,
            events: vec![
                egui::Event::Key {
                    key: egui::Key::Questionmark,
                    physical_key: Some(egui::Key::Slash),
                    pressed: true,
                    repeat: false,
                    modifiers: shift_mods,
                },
                egui::Event::Text("?".into()),
            ],
            ..Default::default()
        };
        let mut phys_ev = Vec::new();
        let _ = ctx.run(phys_q, |ctx| {
            let (ev, _) = tr.collect_events_with_gestures(
                ctx,
                canvas_id,
                rect,
                rect,
                true,
                TouchPointerMode::LeftClick,
                false,
                egui::Modifiers::NONE,
                None,
            );
            phys_ev = ev;
        });
        assert_eq!(
            phys_ev,
            vec![
                InputEvent::Key { code: KeyCode::ShiftLeft, pressed: true },
                InputEvent::Key { code: KeyCode::Slash, pressed: true },
            ]
        );

        // 3. Sticky Ctrl from touch bar + pressing 'c' sends Ctrl+C and marks sticky consumed
        tr.reset();
        let sticky_ctrl = egui::Modifiers {
            ctrl: true,
            command: true,
            ..Default::default()
        };
        let c_raw = egui::RawInput {
            focused: true,
            modifiers: egui::Modifiers::NONE,
            events: vec![egui::Event::Key {
                key: egui::Key::C,
                physical_key: Some(egui::Key::C),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        let mut c_ev = Vec::new();
        let mut consumed = false;
        let _ = ctx.run(c_raw, |ctx| {
            let (ev, g) = tr.collect_events_with_gestures(
                ctx,
                canvas_id,
                rect,
                rect,
                true,
                TouchPointerMode::LeftClick,
                false,
                sticky_ctrl,
                None,
            );
            c_ev = ev;
            consumed = g.consumed_sticky_modifiers;
        });
        assert!(consumed);
        assert_eq!(
            c_ev,
            vec![
                InputEvent::Key { code: KeyCode::ControlLeft, pressed: true },
                InputEvent::Key { code: KeyCode::C, pressed: true },
            ]
        );
    }

    #[test]
    fn gesture_engine_handles_zoomed_pan_scroll_lock_and_stale_touch_recovery() {
        let ctx = egui::Context::default();
        let mut tr = InputTranslator::default();
        let canvas_id = egui::Id::new("cfrd_remote_canvas");
        let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1000.0, 600.0));
        let dev = egui::TouchDeviceId(1);

        // 1. When zoomed in, 1-finger drag pans smoothly without firing left-click drag!
        let pan_raw = egui::RawInput {
            focused: true,
            events: vec![
                egui::Event::Touch {
                    device_id: dev,
                    id: egui::TouchId(1),
                    phase: egui::TouchPhase::Start,
                    pos: egui::pos2(500.0, 300.0),
                    force: None,
                },
                egui::Event::Touch {
                    device_id: dev,
                    id: egui::TouchId(1),
                    phase: egui::TouchPhase::Move,
                    pos: egui::pos2(540.0, 330.0),
                    force: None,
                },
                egui::Event::Touch {
                    device_id: dev,
                    id: egui::TouchId(1),
                    phase: egui::TouchPhase::End,
                    pos: egui::pos2(540.0, 330.0),
                    force: None,
                },
            ],
            ..Default::default()
        };
        let mut pan_ev = Vec::new();
        let mut pan_g = ViewportGesture::default();
        let _ = ctx.run(pan_raw, |ctx| {
            let (ev, g) = tr.collect_events_with_gestures(
                ctx,
                canvas_id,
                rect,
                rect,
                true,
                TouchPointerMode::LeftClick,
                true, // zoomed!
                egui::Modifiers::NONE,
                None,
            );
            pan_ev = ev;
            pan_g = g;
        });
        assert!(pan_ev.is_empty());
        assert!((pan_g.pan_delta.x - 40.0).abs() < 0.1);
        assert!((pan_g.pan_delta.y - 30.0).abs() < 0.1);

        // 2. Two-finger vertical scroll with slight finger distance wobble (8px) must scroll, NOT zoom!
        let scroll_wobble = egui::RawInput {
            focused: true,
            events: vec![
                egui::Event::Touch {
                    device_id: dev,
                    id: egui::TouchId(10),
                    phase: egui::TouchPhase::Start,
                    pos: egui::pos2(460.0, 200.0),
                    force: None,
                },
                egui::Event::Touch {
                    device_id: dev,
                    id: egui::TouchId(11),
                    phase: egui::TouchPhase::Start,
                    pos: egui::pos2(540.0, 200.0),
                    force: None,
                },
                egui::Event::Touch {
                    device_id: dev,
                    id: egui::TouchId(10),
                    phase: egui::TouchPhase::Move,
                    pos: egui::pos2(456.0, 260.0),
                    force: None,
                },
                egui::Event::Touch {
                    device_id: dev,
                    id: egui::TouchId(11),
                    phase: egui::TouchPhase::Move,
                    pos: egui::pos2(544.0, 260.0),
                    force: None,
                },
                egui::Event::Touch {
                    device_id: dev,
                    id: egui::TouchId(10),
                    phase: egui::TouchPhase::End,
                    pos: egui::pos2(456.0, 260.0),
                    force: None,
                },
                egui::Event::Touch {
                    device_id: dev,
                    id: egui::TouchId(11),
                    phase: egui::TouchPhase::End,
                    pos: egui::pos2(544.0, 260.0),
                    force: None,
                },
            ],
            ..Default::default()
        };
        let mut sc_ev = Vec::new();
        let mut sc_g = ViewportGesture::default();
        let _ = ctx.run(scroll_wobble, |ctx| {
            let (ev, g) = tr.collect_events_with_gestures(
                ctx,
                canvas_id,
                rect,
                rect,
                true,
                TouchPointerMode::LeftClick,
                false,
                egui::Modifiers::NONE,
                None,
            );
            sc_ev = ev;
            sc_g = g;
        });
        assert!((sc_g.zoom_delta - 1.0).abs() < 0.001);
        assert!(sc_ev
            .iter()
            .any(|e| matches!(e, InputEvent::MouseScroll { delta_y, .. } if *delta_y > 0.0)));
    }
}
