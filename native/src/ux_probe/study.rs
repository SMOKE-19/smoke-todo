//! An opt-in field diary. Never serialize a Page, a form field or a command response.
use super::{Instant, Page, Result, Store, Uuid, Value, fs};
use chrono::{Local, NaiveDate};
use std::io::Write;

pub(crate) struct Study {
    end: NaiveDate,
    file: fs::File,
    compose: Option<Instant>,
    search: Option<Instant>,
}

impl Study {
    pub(crate) fn open(store: &Store) -> Option<Self> {
        let end = std::env::var("SMOKE_TODO_STUDY_UNTIL").ok()?.parse().ok()?;
        if std::env::args().any(|a| a == "--ux-probe") {
            return None;
        }
        Self::start(store, end).unwrap_or_else(|error| {
            eprintln!("사용성 기록을 시작하지 못했습니다: {error}");
            None
        })
    }

    fn start(store: &Store, end: NaiveDate) -> Result<Option<Self>> {
        let days = (end - Local::now().date_naive()).num_days();
        if !(0..28).contains(&days) {
            return Ok(None);
        }
        let path = store
            .root()
            .join("logs")
            .join(format!("study-{}.csv", Uuid::new_v4()));
        let mut file = fs::File::create_new(path)?;
        writeln!(file, "date,event,elapsed_ms")?;
        Ok(Some(Self {
            end,
            file,
            compose: None,
            search: None,
        }))
    }

    fn record(&mut self, event: &'static str, start: Option<Instant>) {
        let day = Local::now().date_naive();
        if day <= self.end {
            let elapsed = start
                .map(|t| t.elapsed().as_millis().to_string())
                .unwrap_or_default();
            if let Err(error) = writeln!(self.file, "{day},{event},{elapsed}") {
                eprintln!("사용성 기록 실패: {error}");
            }
        }
    }

    pub(crate) fn navigate(&mut self, page: &Page) {
        let search = matches!(page, Page::Palette | Page::Search { .. } | Page::Notes(_));
        if !search && let Some(start) = self.search.take() {
            let opened = matches!(
                page,
                Page::Resource(_)
                    | Page::Document(_)
                    | Page::Mail(_)
                    | Page::Excel { .. }
                    | Page::Note(_)
                    | Page::Task(_)
            );
            self.record(
                if opened { "lookup_open" } else { "lookup_left" },
                Some(start),
            );
        }
        if !matches!(page, Page::Compose(_))
            && let Some(start) = self.compose.take()
        {
            self.record("compose_left", Some(start));
        }
        let feature = match page {
            Page::Compose(_) => {
                self.compose.get_or_insert_with(Instant::now);
                "compose"
            }
            Page::Palette | Page::Search { .. } | Page::Notes(_) => {
                self.search.get_or_insert_with(Instant::now);
                "lookup"
            }
            Page::Contract(_) => "contract",
            Page::Task(_) => "task",
            Page::Board(_) => "board",
            Page::Captures => "captures",
            Page::Excel { .. } => "excel",
            Page::Note(name) if name.ends_with(".excalidraw") => "whiteboard",
            Page::Note(_) => "note",
            Page::Calendar(_) => "calendar",
            _ => return,
        };
        self.record(feature, None);
    }

    pub(crate) fn submitted(&mut self, page: &Page, result: &Result<Value>) {
        match result {
            Err(_) => self.record("submit_error", None),
            Ok(value) if value["queued"] == true && value["run_id"].is_string() => {
                self.record("verification_queued", None)
            }
            Ok(value) if matches!(page, Page::Compose(_)) && value["id"].is_string() => {
                let start = self.compose.take();
                self.record("compose_saved", start);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diary_expires_and_never_includes_user_fields() -> Result<()> {
        let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let store = Store::open(dir.clone())?;
        let today = Local::now().date_naive();
        assert!(Study::start(&store, today.pred_opt().unwrap())?.is_none());
        let mut study = Study::start(&store, today)?.unwrap();
        study.navigate(&Page::Notes("private query".into()));
        study.navigate(&Page::Note("private.md".into()));
        let page = Page::Compose(None);
        study.navigate(&page);
        study.submitted(&page, &Ok(serde_json::json!({"id":"private"})));
        study.submitted(&page, &Err(anyhow::anyhow!("private")));
        study.submitted(&page, &Ok(serde_json::json!({"run_id":"private"})));
        study.submitted(
            &page,
            &Ok(serde_json::json!({"run_id":"private","queued":true})),
        );
        study.end = today.pred_opt().unwrap();
        study.navigate(&Page::Calendar(today));
        drop(study);
        let path = fs::read_dir(dir.join("logs"))?.next().unwrap()?.path();
        let text = fs::read_to_string(path)?;
        assert!(!text.contains("private") && !text.contains("calendar"));
        assert_eq!(text.matches("verification_queued").count(), 1);
        assert!(
            text.contains(",lookup_open,")
                && text.contains(",compose_saved,")
                && text.contains(",submit_error,")
        );
        drop(store);
        fs::remove_dir_all(dir)?;
        Ok(())
    }
}
