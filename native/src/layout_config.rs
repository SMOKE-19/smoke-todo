use super::*;
use smoke_ui::layout::Layout;
use std::{
    fs,
    io::{Read, Write},
    path::Path,
};

const FILE: &str = "layout.json";
const CHOICE: &str = "layout-preset";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    R02,
    Compact,
    Custom,
}

impl Source {
    fn name(self) -> &'static str {
        match self {
            Self::R02 => "R02",
            Self::Compact => "고밀도",
            Self::Custom => "사용자 파일",
        }
    }
}

pub(super) struct Preferences {
    pub active: Layout,
    source: Source,
    pub diagnostic: Option<String>,
}

fn read_file(path: &Path) -> std::io::Result<String> {
    let mut text = String::new();
    if !path.symlink_metadata()?.is_file() {
        return Err(std::io::Error::other("일반 파일만 사용할 수 있습니다"));
    }
    fs::File::open(path)?
        .take(Layout::MAX_BYTES as u64 + 1)
        .read_to_string(&mut text)?;
    Ok(text)
}

impl Preferences {
    pub fn load(root: &Path) -> Self {
        let mut state = Self {
            active: task_surface::default_layout(),
            source: Source::R02,
            diagnostic: None,
        };
        let choice = match read_file(&root.join(CHOICE)) {
            Ok(value) => match value.trim() {
                "r02" => return state,
                "compact" => Ok(Source::Compact),
                "custom" => Ok(Source::Custom),
                _ => Err(anyhow::anyhow!("잘못된 {CHOICE} 값")),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !root.join(FILE).exists() => {
                return state;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Source::Custom),
            Err(e) => Err(e.into()),
        };
        if let Err(error) = choice.and_then(|source| state.apply(root, source, false)) {
            state.diagnostic = Some(format!("배치 오류 · R02 사용: {error}"));
        }
        state
    }

    fn apply(&mut self, root: &Path, source: Source, persist: bool) -> Result<()> {
        let (layout, name) = match source {
            Source::R02 => (task_surface::default_layout(), "r02"),
            Source::Compact => (task_surface::compact_layout(), "compact"),
            Source::Custom => {
                let raw =
                    read_file(&root.join(FILE)).map_err(|e| anyhow::anyhow!("{FILE}: {e}"))?;
                (
                    task_surface::parse_layout(&raw).map_err(anyhow::Error::msg)?,
                    "custom",
                )
            }
        };
        if persist
            && (source != self.source || self.diagnostic.is_some() || !root.join(CHOICE).exists())
        {
            let temp = root.join(format!(".layout-{}.tmp", key()));
            let mut file = fs::File::create_new(&temp)?;
            let result = (|| -> std::io::Result<()> {
                file.write_all(name.as_bytes())?;
                file.sync_all()?;
                drop(file);
                fs::rename(&temp, root.join(CHOICE))
            })();
            if result.is_err() {
                let _ = fs::remove_file(temp);
            }
            result?;
        }
        self.active = layout;
        self.source = source;
        self.diagnostic = None;
        Ok(())
    }

    fn sample(&self, root: &Path) -> Result<()> {
        let mut file = fs::File::create_new(root.join(FILE))
            .map_err(|e| anyhow::anyhow!("{FILE} 새 파일만 만들 수 있습니다: {e}"))?;
        serde_json::to_writer_pretty(&mut file, &self.active)?;
        file.write_all(b"\n")?;
        Ok(())
    }
}

impl Console {
    fn apply_layout(&mut self, source: Source) -> Result<()> {
        if let Err(error) = self.layout_config.apply(self.store.root(), source, true) {
            let message = format!("기존 배치 유지 · {error}");
            self.layout_config.diagnostic = Some(message.clone());
            anyhow::bail!(message);
        }
        self.notice = format!("업무 배치 적용 · {}", source.name());
        Ok(())
    }

    pub(super) fn layout_reload_button(&self, cx: &Cx) -> Button {
        self.action_button("layout.reload", "배치 다시 읽기", cx, |s, _, _| {
            s.apply_layout(Source::Custom)
        })
        .ghost()
    }

    pub(super) fn layout_options(&self, cx: &Cx) -> Div {
        let prefs = &self.layout_config;
        let mut actions = toolbar();
        for (id, label, source) in [
            ("layout.default", "R02 기본값 복귀", Source::R02),
            ("layout.compact", "고밀도", Source::Compact),
        ] {
            actions = actions
                .child(self.action_button(id, label, cx, move |s, _, _| s.apply_layout(source)));
        }
        panel(cx).child(section(format!("카드 · 미리보기 배치 / {}", prefs.source.name())))
            .child(muted("샘플을 만든 뒤 JSON을 편집하고 보드나 여기에서 다시 읽으세요. 기본값 복귀와 고밀도 전환은 원본을 덮어쓰지 않습니다.",cx))
            .child(muted(self.store.root().join(FILE).display().to_string(),cx))
            .child(actions.child(self.action_button("layout.sample", "현재 배치로 샘플 만들기", cx, |s,_,_| {
                s.layout_config.sample(s.store.root())?;
                s.notice = format!("{FILE} 생성 완료 · 수정 후 배치 다시 읽기를 누르세요.");
                Ok(())
            })).child(self.layout_reload_button(cx)))
            .children(prefs.diagnostic.as_ref().map(|error| muted(error,cx).text_color(cx.theme().warning)))
    }
}

#[cfg(test)]
mod tests {
    use super::{FILE, Preferences, Source, fs, key, task_surface};

    #[test]
    fn editing_a_layout_is_isolated_and_preserves_the_original_on_recovery() -> anyhow::Result<()> {
        let dir = std::env::temp_dir().join(format!("layout-{}", key()));
        fs::create_dir(&dir)?;
        let file = dir.join(FILE);
        let mut prefs = Preferences::load(&dir);
        prefs.apply(&dir, Source::Compact, true)?;
        assert_eq!(
            Preferences::load(&dir).active,
            task_surface::compact_layout()
        );
        prefs.sample(&dir)?;
        let mut edited = prefs.active.clone();
        edited.card[1].reverse();
        edited.inspector[0].reverse();
        fs::write(&file, serde_json::to_vec(&edited)?)?;
        prefs.apply(&dir, Source::Custom, true)?;
        assert_eq!(Preferences::load(&dir).active, edited);
        for invalid in [
            "{\"version\":1,".to_string(),
            serde_json::to_string(&edited)?.replace("priority", "due_at"),
            " ".repeat(17000),
        ] {
            fs::write(&file, &invalid)?;
            assert!(prefs.apply(&dir, Source::Custom, true).is_err());
            assert_eq!(prefs.active, edited);
            assert!(prefs.sample(&dir).is_err());
            assert_eq!(fs::read_to_string(&file)?, invalid);
        }
        let fallback = Preferences::load(&dir);
        assert!(fallback.diagnostic.is_some());
        assert_eq!(fallback.active, task_surface::default_layout());
        prefs.apply(&dir, Source::R02, true)?;
        assert!(Preferences::load(&dir).diagnostic.is_none());
        assert_eq!(fs::metadata(file)?.len(), 17000);
        fs::remove_dir_all(dir)?;
        Ok(())
    }
}
