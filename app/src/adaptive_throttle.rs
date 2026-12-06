use std::collections::VecDeque;
use std::time::{Duration, Instant};
use std::{pin, task};

use panelui::r#async::Timer;
use futures_lite::{ready, Stream};
use pin::Pin;
use task::{Context, Poll};

/// Adaptive throttle that adjusts its period based on input stream rate.
/// When the input rate is high, it increases the throttle period to reduce load.
/// When the input rate is low, it uses a shorter period for responsiveness.
pub struct AdaptiveThrottle<S> {
    /// Minimum throttle period (used when input rate is low)
    min_period: Duration,
    /// Maximum throttle period (used when input rate is high)
    max_period: Duration,
    /// Rate threshold: if events per second exceed this, use max_period
    high_rate_threshold: f64,
    /// Rate threshold: if events per second drop below this, use min_period
    low_rate_threshold: f64,
    /// Current throttle period (dynamically adjusted)
    current_period: Duration,
    /// The underlying stream
    stream: S,
    /// Timer for the current throttle period
    timer: Option<Timer>,
    /// Timestamps of recent events for rate calculation
    event_timestamps: VecDeque<Instant>,
    /// Window size for rate calculation
    rate_window: Duration,
}

/// Create an adaptive throttle that adjusts its period based on input rate.
///
/// - `min_period`: Minimum throttle period (maximum responsiveness)
/// - `max_period`: Maximum throttle period (maximum throttling)
/// - `high_rate_threshold`: Events per second above which we use max_period
/// - `low_rate_threshold`: Events per second below which we use min_period
pub fn adaptive_throttle<S: Stream>(
    min_period: Duration,
    max_period: Duration,
    high_rate_threshold: f64,
    low_rate_threshold: f64,
    stream: S,
) -> impl Stream<Item = S::Item> {
    AdaptiveThrottle {
        min_period,
        max_period,
        high_rate_threshold,
        low_rate_threshold,
        current_period: min_period,
        stream,
        timer: None,
        event_timestamps: VecDeque::new(),
        rate_window: Duration::from_secs(2),
    }
}

impl<S: Stream> Stream for AdaptiveThrottle<S> {
    type Item = S::Item;

    fn poll_next(mut self: Pin<&mut Self>, ctx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if let Some(timer) = self.as_mut().timer() {
            ready!(timer.poll_next(ctx));

            let mut stream = self.as_mut().stream();
            let mut last_poll = Poll::Pending;
            let mut events_during_throttle = 0u32;
            while let Poll::Ready(item) = stream.as_mut().poll_next(ctx) {
                if item.is_none() {
                    // Stream has been closed.
                    self.set_timer(None);
                    return Poll::Ready(None);
                }
                events_during_throttle += 1;
                last_poll = Poll::Ready(item)
            }

            // Record timestamps for rate calculation
            if events_during_throttle > 0 {
                let now = Instant::now();
                let this_ref = unsafe { self.as_mut().get_unchecked_mut() };
                this_ref.event_timestamps.push_back(now);
                // Clean up old timestamps outside the rate window
                let cutoff = now - this_ref.rate_window;
                while let Some(&oldest) = this_ref.event_timestamps.front() {
                    if oldest < cutoff {
                        this_ref.event_timestamps.pop_front();
                    } else {
                        break;
                    }
                }
                // Adjust the throttle period based on the current rate
                this_ref.adjust_period();
            }

            if last_poll.is_ready() {
                let period = self.as_ref().get_ref().current_period;
                let timer = Timer::after(period);
                self.set_timer(Some(timer));
            } else {
                self.set_timer(None);
            }
            last_poll
        } else {
            let item = ready!(self.as_mut().stream().poll_next(ctx));
            // Record this event
            let now = Instant::now();
            let this_ref = unsafe { self.as_mut().get_unchecked_mut() };
            this_ref.event_timestamps.push_back(now);
            // Clean up old timestamps
            let cutoff = now - this_ref.rate_window;
            while let Some(&oldest) = this_ref.event_timestamps.front() {
                if oldest < cutoff {
                    this_ref.event_timestamps.pop_front();
                } else {
                    break;
                }
            }
            // Adjust period based on rate
            this_ref.adjust_period();

            let period = this_ref.current_period;
            let timer = Timer::after(period);
            self.set_timer(Some(timer));
            Poll::Ready(item)
        }
    }
}

impl<S> AdaptiveThrottle<S> {
    /// Adjust the current throttle period based on the event rate.
    fn adjust_period(&mut self) {
        if self.event_timestamps.len() < 2 {
            // Not enough data points, use minimum period
            self.current_period = self.min_period;
            return;
        }

        // Calculate events per second over the rate window
        let window_secs = self.rate_window.as_secs_f64();
        let events_per_second = self.event_timestamps.len() as f64 / window_secs;

        // Adjust period based on rate
        if events_per_second >= self.high_rate_threshold {
            // High rate: use maximum throttle period
            self.current_period = self.max_period;
        } else if events_per_second <= self.low_rate_threshold {
            // Low rate: use minimum throttle period
            self.current_period = self.min_period;
        } else {
            // Medium rate: interpolate between min and max period
            let rate_range = self.high_rate_threshold - self.low_rate_threshold;
            let rate_position = events_per_second - self.low_rate_threshold;
            let ratio = rate_position / rate_range;
            let period_range = self.max_period.as_secs_f64() - self.min_period.as_secs_f64();
            let period_offset = ratio * period_range;
            self.current_period =
                Duration::from_secs_f64(self.min_period.as_secs_f64() + period_offset);
        }
    }

    fn timer(self: Pin<&mut Self>) -> Option<Pin<&mut Timer>> {
        if self.timer.is_some() {
            Some(unsafe { self.map_unchecked_mut(|s| s.timer.as_mut().unwrap()) })
        } else {
            None
        }
    }

    fn stream(self: Pin<&mut Self>) -> Pin<&mut S> {
        unsafe { self.map_unchecked_mut(|s| &mut s.stream) }
    }

    fn set_timer(self: Pin<&mut Self>, timer: Option<Timer>) {
        unsafe {
            self.get_unchecked_mut().timer = timer;
        }
    }
}
