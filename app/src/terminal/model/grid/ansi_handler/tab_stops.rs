use std::ops::{Index, IndexMut};

use crate::terminal::model::index::IndexRange;

/// Default tab interval, corresponding to terminfo `it` value.
const INITIAL_TABSTOPS: usize = 8;

#[derive(Clone)]
pub struct TabStops {
    tabs: Vec<bool>,
}

impl TabStops {
    #[inline]
    pub fn new(num_cols: usize) -> TabStops {
        TabStops {
            tabs: IndexRange::from(0..num_cols)
                .map(|i| i % INITIAL_TABSTOPS == 0)
                .collect::<Vec<bool>>(),
        }
    }

    /// Remove all tabstops.
    #[inline]
    pub fn clear_all(&mut self) {
        unsafe {
            std::ptr::write_bytes(self.tabs.as_mut_ptr(), 0, self.tabs.len());
        }
    }

    /// Increase tabstop capacity.
    #[inline]
    pub fn resize(&mut self, num_cols: usize) {
        let mut index = self.tabs.len();
        self.tabs.resize_with(num_cols, || {
            let is_tabstop = index.is_multiple_of(INITIAL_TABSTOPS);
            index += 1;
            is_tabstop
        });
    }
}

impl Index<usize> for TabStops {
    type Output = bool;

    /// 越界容错：终端 resize 变窄后，grid 的列数可能大于 tabs 的容量
    /// （tabs 按创建时列数分配，resize 只扩不缩），此时按默认 tabstop
    /// 间隔计算而不是 panic——主线程 panic 会导致整个应用 abort。
    fn index(&self, index: usize) -> &bool {
        if index < self.tabs.len() {
            &self.tabs[index]
        } else {
            static NOT_TABSTOP: bool = false;
            static TABSTOP: bool = true;
            if index.is_multiple_of(INITIAL_TABSTOPS) {
                &TABSTOP
            } else {
                &NOT_TABSTOP
            }
        }
    }
}

impl IndexMut<usize> for TabStops {
    /// 越界容错：写越界时先扩容再写，避免 panic（见 [`Index`] 的说明）。
    fn index_mut(&mut self, index: usize) -> &mut bool {
        if index >= self.tabs.len() {
            self.resize(index + 1);
        }
        &mut self.tabs[index]
    }
}
