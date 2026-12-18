/// 显示器局部物理像素中的整数矩形，覆盖像素 `[x, x+w) × [y, y+h)`。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PxRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl PxRect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    /// 由两个角点（顺序任意）构造。
    pub fn from_corners(a: (i32, i32), b: (i32, i32)) -> Self {
        let (x0, x1) = (a.0.min(b.0), a.0.max(b.0));
        let (y0, y1) = (a.1.min(b.1), a.1.max(b.1));
        Self::new(x0, y0, x1 - x0, y1 - y0)
    }

    pub const fn right(&self) -> i32 {
        self.x + self.w
    }

    pub const fn bottom(&self) -> i32 {
        self.y + self.h
    }

    pub const fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }

    /// 点是否在矩形内（左上含、右下不含）。
    pub const fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }

    /// 与 `[0,bw) × [0,bh)` 求交。
    pub fn clamp_to(&self, bw: i32, bh: i32) -> Self {
        let x0 = self.x.clamp(0, bw);
        let y0 = self.y.clamp(0, bh);
        let x1 = self.right().clamp(0, bw);
        let y1 = self.bottom().clamp(0, bh);
        Self::new(x0, y0, (x1 - x0).max(0), (y1 - y0).max(0))
    }
}
