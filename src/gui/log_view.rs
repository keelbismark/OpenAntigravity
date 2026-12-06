//! Transient journal controls, independent of the worker and stored settings.

use crate::ops::Level;

pub struct Filter {
    pub query: String,
    pub problems_only: bool,
    pub follow: bool,
}

impl Default for Filter {
    fn default() -> Self {
        Self {
            query: String::new(),
            problems_only: false,
            follow: true,
        }
    }
}

impl Filter {
    pub fn visible<'a>(&self, lines: &'a [(Level, String)]) -> Vec<&'a (Level, String)> {
        let query = self.query.trim().to_lowercase();
        lines
            .iter()
            .filter(|(level, text)| {
                (!self.problems_only || matches!(level, Level::Warn | Level::Err))
                    && (query.is_empty() || text.to_lowercase().contains(&query))
            })
            .collect()
    }

    pub fn copy_text(lines: &[&(Level, String)]) -> String {
        lines
            .iter()
            .map(|(level, text)| format!("[{level:?}] {text}"))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn journal() -> Vec<(Level, String)> {
        vec![
            (Level::Info, "Прокси: подключение".into()),
            (Level::Warn, "ПРОКСИ: задержка".into()),
            (Level::Err, "Ошибка DNS".into()),
            (Level::Ok, "Проверка завершена".into()),
        ]
    }

    #[test]
    fn query_is_case_insensitive_for_cyrillic_and_trims_outer_spaces() {
        let filter = Filter {
            query: "  пРоКсИ  ".into(),
            ..Default::default()
        };
        let log = journal();
        let result = filter.visible(&log);
        assert_eq!(result.len(), 2);
        assert_eq!(result[0].1, "Прокси: подключение");
        assert_eq!(result[1].1, "ПРОКСИ: задержка");
    }

    #[test]
    fn severity_and_query_both_apply_and_copy_contains_only_shown_lines() {
        let filter = Filter {
            query: "ПРОКСИ".into(),
            problems_only: true,
            ..Default::default()
        };
        let log = journal();
        let result = filter.visible(&log);
        assert_eq!(Filter::copy_text(&result), "[Warn] ПРОКСИ: задержка");
        assert_eq!(log.len(), 4, "filtering must never delete log entries");
    }

    #[test]
    fn defaults_show_all_entries_in_order_and_follow_the_tail() {
        let log = journal();
        let filter = Filter::default();
        assert!(filter.follow);
        assert_eq!(filter.visible(&log).len(), log.len());
        let text = Filter::copy_text(&filter.visible(&log));
        assert!(text.starts_with("[Info]"));
        assert!(text.ends_with("[Ok] Проверка завершена"));
    }

    #[test]
    fn empty_and_unmatched_logs_copy_as_empty_text() {
        let filter = Filter {
            query: "нет совпадений".into(),
            ..Default::default()
        };
        assert!(filter.visible(&journal()).is_empty());
        assert!(Filter::copy_text(&filter.visible(&[])).is_empty());
    }
}
