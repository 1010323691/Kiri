//! Only the UI thread advances capture generations. Workers return the ticket
//! they were issued, never a reference to the current overlay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticket(u64);
#[derive(Default, Debug)]
pub struct Sessions {
    serial: u64,
    current: Option<Ticket>,
}
impl Sessions {
    pub fn start(&mut self) -> Ticket {
        self.serial = self
            .serial
            .checked_add(1)
            .expect("capture generation exhausted");
        let ticket = Ticket(self.serial);
        self.current = Some(ticket);
        ticket
    }
    pub fn accepts(&self, ticket: Ticket) -> bool {
        self.current == Some(ticket)
    }
    pub fn cancel(&mut self) {
        self.current = None;
    }
}

// A redraw is requested once on the empty -> pending transition. A release
// flushes the pending move before changing tool/selection state.
#[derive(Default)]
pub struct Motion {
    last: Option<(i32, i32)>,
    stroke: Vec<(i32, i32)>,
}
impl Motion {
    pub fn push(&mut self, p: (i32, i32), ink: bool) -> bool {
        if ink && self.stroke.last() != Some(&p) {
            self.stroke.push(p);
        }
        self.last.replace(p).is_none()
    }
    pub fn take(&mut self) -> Option<((i32, i32), Vec<(i32, i32)>)> {
        self.last
            .take()
            .map(|p| (p, std::mem::take(&mut self.stroke)))
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Display {
    // Native desktop origin supplied by the OS. Never infer it from DPI.
    pub origin: (i32, i32),
    pub pixels: (u32, u32),
    pub logical: (f64, f64),
}
impl Display {
    pub fn desktop(&self, x: f64, y: f64) -> Option<(i32, i32)> {
        fn axis(o: i32, n: u32, l: f64, v: f64) -> Option<i32> {
            if !l.is_finite() || !(0.0..l).contains(&v) || n == 0 {
                return None;
            }
            i32::try_from(i64::from(o) + (v / l * n as f64).floor() as i64).ok()
        }
        Some((
            axis(self.origin.0, self.pixels.0, self.logical.0, x)?,
            axis(self.origin.1, self.pixels.1, self.logical.1, y)?,
        ))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn late_capture_never_reopens_overlay() {
        let mut s = Sessions::default();
        let a = s.start();
        s.cancel();
        assert!(!s.accepts(a));
        let b = s.start();
        assert!(!s.accepts(a));
        assert!(s.accepts(b));
    }
    #[test]
    fn motion_coalesces_without_losing_ink() {
        for ink in [true, false] {
            let mut m = Motion::default();
            for i in 0..1000 {
                assert_eq!(m.push((i, 5), ink), i == 0);
            }
            let (p, stroke) = m.take().unwrap();
            assert_eq!(p, (999, 5));
            assert_eq!(stroke.len(), if ink { 1000 } else { 0 });
            assert!(m.take().is_none());
        }
    }
    #[test]
    fn negative_origin_and_mixed_scale() {
        let left = Display {
            origin: (-1920, -300),
            pixels: (1920, 1080),
            logical: (1920., 1080.),
        };
        let right = Display {
            origin: (0, 0),
            pixels: (3840, 2160),
            logical: (2560., 1440.),
        };
        assert_eq!(left.desktop(1919.9, 300.), Some((-1, 0)));
        assert_eq!(right.desktop(0., 0.), Some((0, 0)));
        assert_eq!(right.desktop(1280., 720.), Some((1920, 1080)));
        assert_eq!(left.desktop(1920., 300.), None);
    }
}
