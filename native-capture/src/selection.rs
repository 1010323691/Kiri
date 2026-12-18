//! 框选状态机（纯逻辑，可单测）。
//!
//! 所有坐标都是**起点所在显示器**的局部物理像素；界面层负责把窗口逻辑坐标换算进来。
//! 选区一旦在某个显示器上开始，就只在该显示器内拖拽、移动、缩放（见报告「跨屏限制」）。

use super::geom::PxRect;

/// 鼠标按键。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
    Other,
}

/// 8 个缩放手柄（含 4 条边的中点）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    NW,
    N,
    NE,
    E,
    SE,
    S,
    SW,
    W,
}

impl Handle {
    pub const ALL: [Handle; 8] = [
        Handle::NW,
        Handle::N,
        Handle::NE,
        Handle::E,
        Handle::SE,
        Handle::S,
        Handle::SW,
        Handle::W,
    ];

    /// 手柄在选区上的相对位置（0 / 0.5 / 1）。
    pub const fn anchor(self) -> (f64, f64) {
        match self {
            Handle::NW => (0.0, 0.0),
            Handle::N => (0.5, 0.0),
            Handle::NE => (1.0, 0.0),
            Handle::E => (1.0, 0.5),
            Handle::SE => (1.0, 1.0),
            Handle::S => (0.5, 1.0),
            Handle::SW => (0.0, 1.0),
            Handle::W => (0.0, 0.5),
        }
    }

    /// 是否移动左 / 上 / 右 / 下边。
    const fn edges(self) -> (bool, bool, bool, bool) {
        match self {
            Handle::NW => (true, true, false, false),
            Handle::N => (false, true, false, false),
            Handle::NE => (false, true, true, false),
            Handle::E => (false, false, true, false),
            Handle::SE => (false, false, true, true),
            Handle::S => (false, false, false, true),
            Handle::SW => (true, false, false, true),
            Handle::W => (true, false, false, false),
        }
    }

    fn cursor(self) -> Cursor {
        match self {
            Handle::NW | Handle::SE => Cursor::ResizeNwse,
            Handle::NE | Handle::SW => Cursor::ResizeNesw,
            Handle::N | Handle::S => Cursor::ResizeNs,
            Handle::E | Handle::W => Cursor::ResizeEw,
        }
    }
}

/// 命中测试结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Handle(Handle),
    Inside,
    Outside,
}

/// 光标形状（界面层映射到 Slint `MouseCursor`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cursor {
    Crosshair,
    Move,
    ResizeNwse,
    ResizeNesw,
    ResizeNs,
    ResizeEw,
}

/// 状态机阶段。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// 尚无选区，等待按下。
    Idle,
    /// 拖出新选区中；`anchor` 为按下点。
    Creating { anchor: (i32, i32) },
    /// 已有选区，静止。
    Selected,
    /// 拖动整个选区。
    Moving { grab: (i32, i32), orig: PxRect },
    /// 拖动手柄缩放。
    Resizing {
        handle: Handle,
        grab: (i32, i32),
        orig: PxRect,
    },
}

/// 输入事件。坐标为 `monitor` 的局部物理像素。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Input {
    Press {
        monitor: usize,
        x: i32,
        y: i32,
        button: Button,
    },
    Move {
        monitor: usize,
        x: i32,
        y: i32,
    },
    Release {
        monitor: usize,
        x: i32,
        y: i32,
        button: Button,
    },
    DoubleClick {
        monitor: usize,
        x: i32,
        y: i32,
    },
    /// Esc 或工具栏 ✕。
    Cancel,
    /// Enter 或工具栏 ✓。
    Confirm,
}

/// 处理一个输入后的结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// 无可见变化。
    Unchanged,
    /// 选区或阶段变了，界面需刷新。
    Changed,
    /// 用户完成：显示器下标与选区。
    Done { monitor: usize, rect: PxRect },
    /// 用户取消（无选区时右键 / Esc / ✕）。
    Cancelled,
}

/// 小于这个尺寸（物理像素）的拖拽视为单击，不产生选区。
pub const MIN_SIZE: i32 = 2;

/// 框选状态机。
#[derive(Clone, Debug)]
pub struct SelectionMachine {
    /// 每个显示器的物理尺寸。
    bounds: Vec<(i32, i32)>,
    /// 每个显示器手柄命中半径（物理像素）。
    hit_radius: Vec<i32>,
    monitor: Option<usize>,
    rect: Option<PxRect>,
    phase: Phase,
}

impl SelectionMachine {
    /// `bounds[i]` 为显示器 i 的物理尺寸，`hit_radius[i]` 为该屏手柄命中半径（物理像素）。
    pub fn new(bounds: Vec<(i32, i32)>, hit_radius: Vec<i32>) -> Self {
        assert_eq!(bounds.len(), hit_radius.len());
        Self {
            bounds,
            hit_radius,
            monitor: None,
            rect: None,
            phase: Phase::Idle,
        }
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// 当前选区所在显示器。
    pub fn monitor(&self) -> Option<usize> {
        self.monitor
    }

    /// 当前选区（拖出中也返回，可能为空矩形）。
    pub fn rect(&self) -> Option<PxRect> {
        self.rect
    }

    /// 直接设定选区（供 P1-T4「复用上次选区」用），会裁到显示器范围内。
    pub fn set_selection(&mut self, monitor: usize, rect: PxRect) -> bool {
        let Some(&(bw, bh)) = self.bounds.get(monitor) else {
            return false;
        };
        let r = rect.clamp_to(bw, bh);
        if r.w < MIN_SIZE || r.h < MIN_SIZE {
            return false;
        }
        self.monitor = Some(monitor);
        self.rect = Some(r);
        self.phase = Phase::Selected;
        true
    }

    /// 方向键微调：仅在已选定（Selected）时生效，平移 `(dx, dy)` 物理像素，保持尺寸并限制在显示器内。
    /// 返回选区是否变化。
    pub fn nudge(&mut self, dx: i32, dy: i32) -> bool {
        if self.phase != Phase::Selected {
            return false;
        }
        let (Some(m), Some(r)) = (self.monitor, self.rect) else {
            return false;
        };
        let (bw, bh) = self.bounds[m];
        let x = (r.x + dx).clamp(0, (bw - r.w).max(0));
        let y = (r.y + dy).clamp(0, (bh - r.h).max(0));
        if x == r.x && y == r.y {
            return false;
        }
        self.rect = Some(PxRect::new(x, y, r.w, r.h));
        true
    }

    /// 更新某屏的手柄命中半径（视图缩放变化时）。
    pub fn set_hit_radius(&mut self, monitor: usize, radius: i32) {
        if let Some(r) = self.hit_radius.get_mut(monitor) {
            *r = radius.max(1);
        }
    }

    /// 命中测试：先手柄（角优先于边），再选区内部。
    pub fn hit_test(&self, monitor: usize, x: i32, y: i32) -> Hit {
        let (Some(m), Some(r)) = (self.monitor, self.rect) else {
            return Hit::Outside;
        };
        if m != monitor || r.is_empty() {
            return Hit::Outside;
        }
        let rad = self.hit_radius[m];
        let near = |px: i32, py: i32| (x - px).abs() <= rad && (y - py).abs() <= rad;
        // 角
        for h in [Handle::NW, Handle::NE, Handle::SE, Handle::SW] {
            let (px, py) = handle_point(r, h);
            if near(px, py) {
                return Hit::Handle(h);
            }
        }
        // 边中点手柄，以及整条边（命中带同宽），方便抓取
        let in_x = x >= r.x && x <= r.right();
        let in_y = y >= r.y && y <= r.bottom();
        if in_x && (y - r.y).abs() <= rad {
            return Hit::Handle(Handle::N);
        }
        if in_x && (y - r.bottom()).abs() <= rad {
            return Hit::Handle(Handle::S);
        }
        if in_y && (x - r.x).abs() <= rad {
            return Hit::Handle(Handle::W);
        }
        if in_y && (x - r.right()).abs() <= rad {
            return Hit::Handle(Handle::E);
        }
        if r.contains(x, y) {
            return Hit::Inside;
        }
        Hit::Outside
    }

    /// 某点应显示的光标。
    pub fn cursor_at(&self, monitor: usize, x: i32, y: i32) -> Cursor {
        match self.phase {
            Phase::Moving { .. } => Cursor::Move,
            Phase::Resizing { handle, .. } => handle.cursor(),
            Phase::Creating { .. } => Cursor::Crosshair,
            Phase::Idle | Phase::Selected => match self.hit_test(monitor, x, y) {
                Hit::Handle(h) => h.cursor(),
                Hit::Inside => Cursor::Move,
                Hit::Outside => Cursor::Crosshair,
            },
        }
    }

    fn clamp_point(&self, monitor: usize, x: i32, y: i32) -> (i32, i32) {
        let (bw, bh) = self.bounds[monitor];
        (x.clamp(0, bw), y.clamp(0, bh))
    }

    /// 处理一个输入。
    pub fn handle(&mut self, input: Input) -> Outcome {
        match input {
            Input::Cancel => Outcome::Cancelled,
            Input::Confirm => self.confirm(),
            Input::Press {
                monitor,
                x,
                y,
                button,
            } => {
                if monitor >= self.bounds.len() {
                    return Outcome::Unchanged;
                }
                match button {
                    Button::Right => self.right_press(),
                    Button::Other => Outcome::Unchanged,
                    Button::Left => self.press(monitor, x, y),
                }
            }
            Input::Move { monitor, x, y } => self.drag(monitor, x, y),
            Input::Release {
                monitor,
                x,
                y,
                button,
            } => {
                if button != Button::Left {
                    return Outcome::Unchanged;
                }
                self.release(monitor, x, y)
            }
            Input::DoubleClick { monitor, x, y } => {
                // Slint 在「松开」事件之前回调双击，此时第二次按下已进入 Moving，一并结束。
                if matches!(self.phase, Phase::Selected | Phase::Moving { .. })
                    && self.hit_test(monitor, x, y) == Hit::Inside
                {
                    self.phase = Phase::Selected;
                    self.confirm()
                } else {
                    Outcome::Unchanged
                }
            }
        }
    }

    /// 右键（P1-T2 审核决定）：有选区（静止）时先清选区；无选区时取消截图；拖拽中忽略。
    fn right_press(&mut self) -> Outcome {
        match self.phase {
            Phase::Selected => {
                self.rect = None;
                self.monitor = None;
                self.phase = Phase::Idle;
                Outcome::Changed
            }
            Phase::Idle => Outcome::Cancelled,
            _ => Outcome::Unchanged,
        }
    }

    fn confirm(&self) -> Outcome {
        match (self.monitor, self.rect, self.phase) {
            (Some(monitor), Some(rect), Phase::Selected) if !rect.is_empty() => {
                Outcome::Done { monitor, rect }
            }
            _ => Outcome::Unchanged,
        }
    }

    fn press(&mut self, monitor: usize, x: i32, y: i32) -> Outcome {
        // 拖拽中又收到按下（理论上不会），忽略。
        if !matches!(self.phase, Phase::Idle | Phase::Selected) {
            return Outcome::Unchanged;
        }
        let (x, y) = self.clamp_point(monitor, x, y);
        match self.hit_test(monitor, x, y) {
            Hit::Handle(handle) => {
                let orig = self.rect.unwrap_or_default();
                self.phase = Phase::Resizing {
                    handle,
                    grab: (x, y),
                    orig,
                };
                Outcome::Changed
            }
            Hit::Inside => {
                let orig = self.rect.unwrap_or_default();
                self.phase = Phase::Moving { grab: (x, y), orig };
                Outcome::Changed
            }
            Hit::Outside => {
                // 在选区外按下：丢弃旧选区，在本显示器上开始新选区。
                self.monitor = Some(monitor);
                self.rect = Some(PxRect::new(x, y, 0, 0));
                self.phase = Phase::Creating { anchor: (x, y) };
                Outcome::Changed
            }
        }
    }

    fn drag(&mut self, monitor: usize, x: i32, y: i32) -> Outcome {
        let Some(m) = self.monitor else {
            return Outcome::Unchanged;
        };
        // 坐标来自别的显示器窗口：只在静止阶段可能发生（悬停），不影响选区。
        if m != monitor {
            return Outcome::Unchanged;
        }
        let (bw, bh) = self.bounds[m];
        let (x, y) = self.clamp_point(m, x, y);
        let new_rect = match self.phase {
            Phase::Idle | Phase::Selected => return Outcome::Unchanged,
            Phase::Creating { anchor } => PxRect::from_corners(anchor, (x, y)),
            Phase::Moving { grab, orig } => {
                let nx = (orig.x + x - grab.0).clamp(0, (bw - orig.w).max(0));
                let ny = (orig.y + y - grab.1).clamp(0, (bh - orig.h).max(0));
                PxRect::new(nx, ny, orig.w, orig.h)
            }
            Phase::Resizing { handle, grab, orig } => {
                let (dl, dt, dr, db) = handle.edges();
                let (dx, dy) = (x - grab.0, y - grab.1);
                let mut l = orig.x;
                let mut t = orig.y;
                let mut r = orig.right();
                let mut b = orig.bottom();
                if dl {
                    l += dx;
                }
                if dr {
                    r += dx;
                }
                if dt {
                    t += dy;
                }
                if db {
                    b += dy;
                }
                // 拖过对边时自动翻转。
                PxRect::from_corners(
                    (l.clamp(0, bw), t.clamp(0, bh)),
                    (r.clamp(0, bw), b.clamp(0, bh)),
                )
            }
        };
        if self.rect == Some(new_rect) {
            return Outcome::Unchanged;
        }
        self.rect = Some(new_rect);
        Outcome::Changed
    }

    fn release(&mut self, monitor: usize, x: i32, y: i32) -> Outcome {
        if matches!(self.phase, Phase::Idle | Phase::Selected) {
            return Outcome::Unchanged;
        }
        // 先用松开点更新一次，再结束拖拽。
        self.drag(monitor, x, y);
        let r = self.rect.unwrap_or_default();
        if r.w < MIN_SIZE || r.h < MIN_SIZE {
            if matches!(self.phase, Phase::Creating { .. }) {
                // 单击 / 极小拖拽：不形成选区（P1-T4 会把单击用于选中窗口）。
                self.rect = None;
                self.monitor = None;
                self.phase = Phase::Idle;
                return Outcome::Changed;
            }
            // 缩放到退化：回到缩放前。
            if let Phase::Resizing { orig, .. } = self.phase {
                self.rect = Some(orig);
            }
        }
        self.phase = Phase::Selected;
        Outcome::Changed
    }
}

/// 手柄中心点（物理像素）。
pub fn handle_point(r: PxRect, h: Handle) -> (i32, i32) {
    let (fx, fy) = h.anchor();
    (
        r.x + (r.w as f64 * fx).round() as i32,
        r.y + (r.h as f64 * fy).round() as i32,
    )
}

#[cfg(test)]
mod nudge_tests {
    use super::*;

    #[test]
    fn nudge_moves_and_clamps() {
        let mut m = SelectionMachine::new(vec![(100, 80)], vec![4]);
        assert!(!m.nudge(1, 0), "未选定时不动");
        assert!(m.set_selection(0, PxRect::new(10, 10, 20, 20)));
        assert!(m.nudge(1, 0));
        assert_eq!(m.rect(), Some(PxRect::new(11, 10, 20, 20)));
        assert!(m.nudge(-10, -10));
        assert_eq!(m.rect(), Some(PxRect::new(1, 0, 20, 20)));
        assert!(m.nudge(1000, 1000));
        assert_eq!(m.rect(), Some(PxRect::new(80, 60, 20, 20)));
        assert!(!m.nudge(1, 1), "到边后不再变化");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(m: usize, x: i32, y: i32) -> Input {
        Input::Press {
            monitor: m,
            x,
            y,
            button: Button::Left,
        }
    }
    fn mv(m: usize, x: i32, y: i32) -> Input {
        Input::Move { monitor: m, x, y }
    }
    fn release(m: usize, x: i32, y: i32) -> Input {
        Input::Release {
            monitor: m,
            x,
            y,
            button: Button::Left,
        }
    }

    /// 两屏：0 号 1920×1080（半径 10），1 号 2880×1620（150%，半径 15）。
    fn machine() -> SelectionMachine {
        SelectionMachine::new(vec![(1920, 1080), (2880, 1620)], vec![10, 15])
    }

    fn select(sm: &mut SelectionMachine, m: usize, a: (i32, i32), b: (i32, i32)) {
        sm.handle(press(m, a.0, a.1));
        sm.handle(mv(m, b.0, b.1));
        sm.handle(release(m, b.0, b.1));
    }

    #[test]
    fn create_by_drag_any_direction() {
        let mut sm = machine();
        assert_eq!(sm.phase(), Phase::Idle);
        assert_eq!(sm.handle(press(0, 500, 400)), Outcome::Changed);
        assert!(matches!(sm.phase(), Phase::Creating { .. }));
        assert_eq!(sm.handle(mv(0, 300, 200)), Outcome::Changed);
        assert_eq!(sm.rect(), Some(PxRect::new(300, 200, 200, 200)));
        assert_eq!(sm.handle(mv(0, 300, 200)), Outcome::Unchanged);
        assert_eq!(sm.handle(release(0, 310, 190)), Outcome::Changed);
        assert_eq!(sm.phase(), Phase::Selected);
        assert_eq!(sm.rect(), Some(PxRect::new(310, 190, 190, 210)));
        assert_eq!(sm.monitor(), Some(0));
    }

    #[test]
    fn click_without_drag_makes_no_selection() {
        let mut sm = machine();
        sm.handle(press(0, 100, 100));
        sm.handle(release(0, 101, 100));
        assert_eq!(sm.phase(), Phase::Idle);
        assert_eq!(sm.rect(), None);
        assert_eq!(sm.handle(Input::Confirm), Outcome::Unchanged);
    }

    #[test]
    fn drag_is_clamped_to_start_monitor() {
        let mut sm = machine();
        // 在 1 号屏开始，拖到窗口外（负坐标、超出右下）
        sm.handle(press(1, 100, 100));
        sm.handle(mv(1, -500, 5000));
        assert_eq!(sm.rect(), Some(PxRect::new(0, 100, 100, 1520)));
        // 别的显示器窗口发来的移动被忽略
        assert_eq!(sm.handle(mv(0, 10, 10)), Outcome::Unchanged);
        sm.handle(release(1, 9999, -9999));
        assert_eq!(sm.rect(), Some(PxRect::new(100, 0, 2780, 100)));
        assert_eq!(sm.monitor(), Some(1));
    }

    #[test]
    fn new_press_outside_restarts_on_other_monitor() {
        let mut sm = machine();
        select(&mut sm, 0, (100, 100), (300, 300));
        // 在 1 号屏按下：旧选区作废，新选区归 1 号屏
        sm.handle(press(1, 50, 60));
        assert_eq!(sm.monitor(), Some(1));
        sm.handle(mv(1, 150, 160));
        sm.handle(release(1, 150, 160));
        assert_eq!(sm.rect(), Some(PxRect::new(50, 60, 100, 100)));
    }

    #[test]
    fn move_whole_selection_clamped() {
        let mut sm = machine();
        select(&mut sm, 0, (100, 100), (300, 250));
        assert_eq!(sm.hit_test(0, 200, 200), Hit::Inside);
        sm.handle(press(0, 200, 200));
        assert!(matches!(sm.phase(), Phase::Moving { .. }));
        sm.handle(mv(0, 250, 230));
        assert_eq!(sm.rect(), Some(PxRect::new(150, 130, 200, 150)));
        // 拖出屏幕：贴边，尺寸不变
        sm.handle(mv(0, 5000, 5000));
        assert_eq!(sm.rect(), Some(PxRect::new(1720, 930, 200, 150)));
        sm.handle(mv(0, -5000, -5000));
        assert_eq!(sm.rect(), Some(PxRect::new(0, 0, 200, 150)));
        sm.handle(release(0, -5000, -5000));
        assert_eq!(sm.phase(), Phase::Selected);
    }

    #[test]
    fn eight_handles_hit_and_resize() {
        let r0 = PxRect::new(100, 100, 200, 100);
        let cases = [
            (Handle::NW, (-10, -20), PxRect::new(90, 80, 210, 120)),
            (Handle::N, (-10, -20), PxRect::new(100, 80, 200, 120)),
            (Handle::NE, (10, -20), PxRect::new(100, 80, 210, 120)),
            (Handle::E, (10, 20), PxRect::new(100, 100, 210, 100)),
            (Handle::SE, (10, 20), PxRect::new(100, 100, 210, 120)),
            (Handle::S, (10, 20), PxRect::new(100, 100, 200, 120)),
            (Handle::SW, (-10, 20), PxRect::new(90, 100, 210, 120)),
            (Handle::W, (-10, 20), PxRect::new(90, 100, 210, 100)),
        ];
        for (h, (dx, dy), expect) in cases {
            let mut sm = machine();
            assert!(sm.set_selection(0, r0));
            let (hx, hy) = handle_point(r0, h);
            // 命中半径内偏 3 px 仍命中
            assert_eq!(sm.hit_test(0, hx + 3, hy - 3), Hit::Handle(h), "{h:?}");
            sm.handle(press(0, hx + 3, hy - 3));
            assert!(matches!(sm.phase(), Phase::Resizing { handle, .. } if handle == h));
            sm.handle(mv(0, hx + 3 + dx, hy - 3 + dy));
            sm.handle(release(0, hx + 3 + dx, hy - 3 + dy));
            assert_eq!(sm.rect(), Some(expect), "{h:?}");
            assert_eq!(sm.phase(), Phase::Selected);
        }
    }

    #[test]
    fn resize_past_opposite_edge_flips() {
        let mut sm = machine();
        sm.set_selection(0, PxRect::new(100, 100, 200, 100));
        sm.handle(press(0, 300, 200)); // SE
        sm.handle(mv(0, 50, 60));
        sm.handle(release(0, 50, 60));
        assert_eq!(sm.rect(), Some(PxRect::new(50, 60, 50, 40)));
    }

    #[test]
    fn resize_to_degenerate_restores() {
        let mut sm = machine();
        sm.set_selection(0, PxRect::new(100, 100, 200, 100));
        sm.handle(press(0, 300, 150)); // E
        sm.handle(mv(0, 100, 150));
        sm.handle(release(0, 100, 150));
        assert_eq!(sm.rect(), Some(PxRect::new(100, 100, 200, 100)));
    }

    #[test]
    fn resize_clamped_to_monitor() {
        let mut sm = machine();
        sm.set_selection(1, PxRect::new(2700, 1500, 100, 100));
        sm.handle(press(1, 2800, 1600)); // SE
        sm.handle(mv(1, 4000, 4000));
        sm.handle(release(1, 4000, 4000));
        assert_eq!(sm.rect(), Some(PxRect::new(2700, 1500, 180, 120)));
    }

    #[test]
    fn hit_radius_per_monitor() {
        let mut sm = machine();
        sm.set_selection(1, PxRect::new(100, 100, 400, 400));
        // 1 号屏半径 15：角外 14 px 仍命中
        assert_eq!(sm.hit_test(1, 86, 86), Hit::Handle(Handle::NW));
        assert_eq!(sm.hit_test(1, 84, 84), Hit::Outside);
        // 边中段命中边手柄
        assert_eq!(sm.hit_test(1, 250, 105), Hit::Handle(Handle::N));
        assert_eq!(sm.hit_test(1, 495, 300), Hit::Handle(Handle::E));
        // 别的屏同坐标不命中
        assert_eq!(sm.hit_test(0, 100, 100), Hit::Outside);
    }

    #[test]
    fn cancel_paths() {
        let mut sm = machine();
        assert_eq!(sm.handle(Input::Cancel), Outcome::Cancelled);
        select(&mut sm, 0, (10, 10), (100, 100));
        let right = Input::Press {
            monitor: 0,
            x: 50,
            y: 50,
            button: Button::Right,
        };
        // 有选区：右键先清选区
        assert_eq!(sm.handle(right), Outcome::Changed);
        assert_eq!(sm.phase(), Phase::Idle);
        assert_eq!(sm.rect(), None);
        // 无选区：右键取消
        assert_eq!(sm.handle(right), Outcome::Cancelled);
        // 拖拽中右键：忽略
        sm.handle(press(0, 10, 10));
        assert_eq!(sm.handle(right), Outcome::Unchanged);
        assert_eq!(
            sm.handle(Input::Press {
                monitor: 0,
                x: 50,
                y: 50,
                button: Button::Other
            }),
            Outcome::Unchanged
        );
    }

    #[test]
    fn confirm_paths() {
        let mut sm = machine();
        select(&mut sm, 1, (10, 20), (110, 220));
        // 拖拽进行中不能完成
        sm.handle(press(1, 50, 50));
        assert_eq!(sm.handle(Input::Confirm), Outcome::Unchanged);
        sm.handle(release(1, 50, 50));
        let done = Outcome::Done {
            monitor: 1,
            rect: PxRect::new(10, 20, 100, 200),
        };
        assert_eq!(sm.handle(Input::Confirm), done);
        // 双击选区内也完成（第二次按下已进入 Moving 也算）；选区外不完成
        sm.handle(press(1, 50, 50));
        assert_eq!(
            sm.handle(Input::DoubleClick {
                monitor: 1,
                x: 50,
                y: 50
            }),
            done
        );
        assert_eq!(sm.phase(), Phase::Selected);
        assert_eq!(
            sm.handle(Input::DoubleClick {
                monitor: 1,
                x: 50,
                y: 50
            }),
            done
        );
        assert_eq!(
            sm.handle(Input::DoubleClick {
                monitor: 1,
                x: 500,
                y: 500
            }),
            Outcome::Unchanged
        );
    }

    #[test]
    fn cursors() {
        let mut sm = machine();
        assert_eq!(sm.cursor_at(0, 5, 5), Cursor::Crosshair);
        sm.set_selection(0, PxRect::new(100, 100, 200, 100));
        assert_eq!(sm.cursor_at(0, 100, 100), Cursor::ResizeNwse);
        assert_eq!(sm.cursor_at(0, 300, 100), Cursor::ResizeNesw);
        assert_eq!(sm.cursor_at(0, 200, 200), Cursor::ResizeNs);
        assert_eq!(sm.cursor_at(0, 100, 150), Cursor::ResizeEw);
        assert_eq!(sm.cursor_at(0, 200, 150), Cursor::Move);
        assert_eq!(sm.cursor_at(0, 600, 600), Cursor::Crosshair);
    }

    #[test]
    fn set_selection_validates() {
        let mut sm = machine();
        assert!(!sm.set_selection(5, PxRect::new(0, 0, 10, 10)));
        assert!(!sm.set_selection(0, PxRect::new(5000, 0, 10, 10)));
        assert!(sm.set_selection(0, PxRect::new(1900, 1000, 100, 100)));
        assert_eq!(sm.rect(), Some(PxRect::new(1900, 1000, 20, 80)));
    }
}
