// Geometry is in physical pixels relative to the virtual desktop. Negative
// coordinates are valid when a monitor sits left of or above the primary one.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LayoutPreset {
    pub name: String,
    pub layout: i32,
    pub gap: i32,
    pub split: i32,
}
impl Default for LayoutPreset {
    fn default() -> Self {
        Self {
            name: String::new(),
            layout: 3,
            gap: 0,
            split: 60,
        }
    }
}
impl LayoutPreset {
    pub fn normalize(&mut self) {
        self.name = self.name.trim().chars().take(32).collect();
        self.layout = self.layout.clamp(0, 6);
        self.gap = self.gap.clamp(0, 32);
        self.split = self.split.clamp(30, 70);
    }
}
#[cfg(test)]
pub fn zone_count(layout: i32) -> usize {
    match layout {
        0 | 1 => 2,
        2 | 3 | 5 => 3,
        4 => 4,
        6 => 1,
        _ => 3,
    }
}
pub fn layout_name(layout: i32) -> &'static str {
    match layout {
        0 => "Dua kolom",
        1 => "Dua baris",
        2 => "Tiga kolom",
        3 => "Utama kiri",
        4 => "Empat bidang",
        5 => "Utama tengah",
        6 => "Penuh",
        _ => "Utama kiri",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    pub pin: bool,
    pub zones: bool,
    pub shift: bool,
    pub layout: i32,
    pub gap: i32,
    pub split: i32,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            pin: true,
            zones: true,
            shift: true,
            layout: 3,
            gap: 0,
            split: 60,
        }
    }
}
impl Options {
    pub fn normalize(&mut self) {
        self.shift = true;
        self.layout = self.layout.clamp(0, 6);
        self.gap = self.gap.clamp(0, 32);
        self.split = self.split.clamp(30, 70);
    }
    pub fn areas(&self, work: Area) -> Vec<Area> {
        let mut config = *self;
        config.normalize();
        let gap = config.gap.min(work.w.min(work.h) / 12).max(0);
        let space = work.inset(gap);
        let split = config.split;
        match config.layout {
            0 => space.parts(&[50, 50], true, gap),
            1 => space.parts(&[50, 50], false, gap),
            2 => space.parts(&[1, 1, 1], true, gap),
            3 => {
                let col = space.parts(&[split, 100 - split], true, gap);
                let mut result = vec![col[0]];
                result.extend(col[1].parts(&[1, 1], false, gap));
                result
            }
            4 => space
                .parts(&[1, 1], false, gap)
                .into_iter()
                .flat_map(|r| r.parts(&[1, 1], true, gap))
                .collect(),
            6 => vec![space],
            _ => space.parts(&[100 - split, 2 * split, 100 - split], true, gap),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}
impl Area {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }
    pub fn contains(self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
    fn inset(self, n: i32) -> Self {
        Self::new(self.x + n, self.y + n, self.w - 2 * n, self.h - 2 * n)
    }
    fn parts(self, weights: &[i32], columns: bool, gap: i32) -> Vec<Self> {
        let available = (if columns { self.w } else { self.h }) - gap * (weights.len() as i32 - 1);
        let total = weights.iter().sum::<i32>();
        let mut n = 0;
        weights
            .iter()
            .enumerate()
            .map(|(i, weight)| {
                let start = available * n / total;
                n += weight;
                let size = available * n / total - start;
                let offset = start + i as i32 * gap;
                if columns {
                    Self::new(self.x + offset, self.y, size, self.h)
                } else {
                    Self::new(self.x, self.y + offset, self.w, size)
                }
            })
            .collect()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_layout_fits_negative_monitor() {
        for (layout, count) in [2, 2, 3, 3, 4, 3].into_iter().enumerate() {
            for gap in [0, 8, 32] {
                let r = Area::new(-1921, -177, 1921, 1081);
                let a = Options {
                    layout: layout as i32,
                    gap,
                    ..Default::default()
                }
                .areas(r);
                assert_eq!(a.len(), count);
                for (i, z) in a.iter().enumerate() {
                    assert!(r.contains(z.x, z.y) && r.contains(z.x + z.w - 1, z.y + z.h - 1));
                    assert!(z.w > 0 && z.h > 0);
                    for b in &a[..i] {
                        assert!(
                            z.x + z.w + gap <= b.x
                                || b.x + b.w + gap <= z.x
                                || z.y + z.h + gap <= b.y
                                || b.y + b.h + gap <= z.y
                        )
                    }
                }
                assert_eq!(a.last().unwrap().x + a.last().unwrap().w, r.x + r.w - gap);
                assert_eq!(a.last().unwrap().y + a.last().unwrap().h, r.y + r.h - gap);
            }
        }
    }
    #[test]
    fn weighted_layout_and_hit_test() {
        let o = Options {
            gap: 0,
            ..Default::default()
        };
        let a = o.areas(Area::new(0, 0, 1000, 700));
        assert_eq!(a[0].w, 600);
        assert_eq!(a[1].h, 350);
        assert_eq!(a.iter().position(|z| z.contains(600, 350)), Some(2));
        assert_eq!(a.iter().position(|z| z.contains(1000, 350)), None);
        let full = Options {
            layout: 6,
            gap: 0,
            ..Default::default()
        }
        .areas(Area::new(0, 0, 1000, 700));
        assert_eq!(full, vec![Area::new(0, 0, 1000, 700)]);
        assert_eq!(zone_count(4), 4);
        assert_eq!(zone_count(6), 1);
    }
}
