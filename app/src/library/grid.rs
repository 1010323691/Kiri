// Keep the model in asset order. Date headings never masquerade as selectable assets.
use super::{AssetRow, Library};
use slint::{ComponentHandle, Model};

pub fn layout(items: &mut [AssetRow], cols: usize, records: bool) -> f32 {
    let cols = cols.max(1);
    let mut y = if records { 20. } else { 8. };
    let mut start = 0;
    while start < items.len() {
        let mut end = start + 1;
        while end < items.len() && (records || items[end].day == items[start].day) {
            end += 1;
        }
        if !records {
            y += 42.;
        }
        let count = end - start;
        for (n, r) in items[start..end].iter_mut().enumerate() {
            r.top = y;
            r.column = (n % cols) as i32;
            r.group_count = if n == 0 && !records { count as i32 } else { 0 };
            if n % cols == cols - 1 || n + 1 == count {
                y += if records { 102. } else { 268. };
            }
        }
        start = end;
    }
    y + 12.
}

pub fn bind(ui: &Library) {
    let weak = ui.as_weak();
    ui.on_reflow(move || {
        let Some(u) = weak.upgrade() else { return };
        if u.get_viewer() {
            return;
        }
        let rows = u.get_rows();
        let mut v = rows.iter().collect::<Vec<_>>();
        let height = layout(
            &mut v,
            u.get_columns() as usize,
            matches!(u.get_section(), 5 | 7),
        );
        for (i, r) in v.into_iter().enumerate() {
            rows.set_row_data(i, r);
        }
        u.set_grid_height(height);
    });
    let weak = ui.as_weak();
    ui.on_locate_row(move |offset| {
        let Some(u) = weak.upgrade() else { return 0 };
        let model = u.get_rows();
        let mut low = 0;
        let mut high = model.row_count();
        while low < high {
            let mid = low + (high - low) / 2;
            if model
                .row_data(mid)
                .is_some_and(|r| r.top + u.get_pitch() <= offset)
            {
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        low as i32
    });
}

#[test]
fn day_breaks_preserve_indices_and_partial_rows() {
    let mut rows = vec![AssetRow::default(); 5];
    for r in &mut rows[3..] {
        r.day = "older".into();
    }
    layout(&mut rows, 2, false);
    assert_eq!(
        rows.iter()
            .map(|r| (r.column, r.group_count, r.top as i32))
            .collect::<Vec<_>>(),
        [
            (0, 3, 50),
            (1, 0, 50),
            (0, 0, 318),
            (0, 2, 628),
            (1, 0, 628)
        ]
    );
    layout(&mut rows, 1, true);
    assert_eq!(rows[4].top, 428.);
    assert!(rows.iter().all(|r| r.group_count == 0));
}
