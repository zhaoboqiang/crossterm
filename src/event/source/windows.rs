use std::collections::HashSet;
use std::time::Duration;

use crossterm_winapi::{Console, Handle, InputRecord, ScreenBuffer};

use crate::event::{
    Event,
    sys::windows::{parse::MouseButtonsPressed, poll::WinApiPoll},
};

#[cfg(feature = "event-stream")]
use crate::event::sys::Waker;
use crate::event::{
    internal::InternalEvent,
    source::EventSource,
    sys::windows::parse::{
        buffer_resize, handle_key_event, handle_mouse_event, is_unpaired_release,
    },
    timeout::PollTimeout,
};
pub(crate) struct WindowsEventSource {
    console: Console,
    poll: WinApiPoll,
    surrogate_buffer: Option<u16>,
    mouse_buttons_pressed: MouseButtonsPressed,
    /// Virtual-key code, scan code and enhanced-key flag of the keys whose presses were read, so
    /// that a release without one is dropped (see `parse::is_unpaired_release`).
    pressed_keys: HashSet<(u16, u16, bool)>,
    /// The window size as of the last resize reported, in the terms of the console's size
    /// records (`srWindow` extents), starting from the current one, so that the size the console
    /// reports for the alternate screen is not a resize (see `parse::buffer_resize`).
    known_size: Option<(i16, i16)>,
}

impl WindowsEventSource {
    pub(crate) fn new() -> std::io::Result<WindowsEventSource> {
        let console = Console::from(Handle::current_in_handle()?);
        let known_size = ScreenBuffer::current()
            .and_then(|buffer| buffer.info())
            .ok()
            .map(|info| {
                let size = info.terminal_size();
                (size.width, size.height)
            });
        Ok(WindowsEventSource {
            console,

            #[cfg(not(feature = "event-stream"))]
            poll: WinApiPoll::new(),
            #[cfg(feature = "event-stream")]
            poll: WinApiPoll::new()?,

            surrogate_buffer: None,
            mouse_buttons_pressed: MouseButtonsPressed::default(),
            pressed_keys: HashSet::new(),
            known_size,
        })
    }
}

impl EventSource for WindowsEventSource {
    fn try_read(&mut self, timeout: Option<Duration>) -> std::io::Result<Option<InternalEvent>> {
        let poll_timeout = PollTimeout::new(timeout);

        loop {
            if let Some(event_ready) = self.poll.poll(poll_timeout.leftover())? {
                let number = self.console.number_of_console_input_events()?;
                if event_ready && number != 0 {
                    let event = match self.console.read_single_input_event()? {
                        InputRecord::KeyEvent(record) => {
                            // The key-up of the Enter that launched the program arrives as a
                            // release without a press; don't pass it on as a key release.
                            if is_unpaired_release(&record, &mut self.pressed_keys) {
                                None
                            } else {
                                handle_key_event(record, &mut self.surrogate_buffer)
                            }
                        }
                        InputRecord::MouseEvent(record) => {
                            let mouse_event =
                                handle_mouse_event(record, &self.mouse_buttons_pressed);
                            self.mouse_buttons_pressed = MouseButtonsPressed {
                                left: record.button_state.left_button(),
                                right: record.button_state.right_button(),
                                middle: record.button_state.middle_button(),
                            };

                            mouse_event
                        }
                        InputRecord::WindowBufferSizeEvent(record) => {
                            buffer_resize(&mut self.known_size, (record.size.x, record.size.y))
                                .map(|(columns, rows)| Event::Resize(columns, rows))
                        }
                        InputRecord::FocusEvent(record) => {
                            let event = if record.set_focus {
                                Event::FocusGained
                            } else {
                                Event::FocusLost
                            };
                            Some(event)
                        }
                        _ => None,
                    };

                    if let Some(event) = event {
                        return Ok(Some(InternalEvent::Event(event)));
                    }
                }
            }

            if poll_timeout.elapsed() {
                return Ok(None);
            }
        }
    }

    #[cfg(feature = "event-stream")]
    fn waker(&self) -> Waker {
        self.poll.waker()
    }
}
