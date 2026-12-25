//! Keep GPUI Kit 0.13.0's component paths without linking its default asset bundle.
use gpui_kit::{AssetSource, Result, SharedString, assets::icon_assets};
use std::{borrow::Cow, sync::OnceLock};

// Only files identical to the pinned Lucide 1.43.0 archive (see vendor/smoke-ui/THIRD-PARTY.md).
icon_assets!(
    Defaults,
    [
        ALargeSmall,
        ArrowDown,
        ArrowLeft,
        ArrowRight,
        ArrowUp,
        Asterisk,
        Ban,
        BatteryCharging,
        BatteryFull,
        BatteryLow,
        BatteryMedium,
        BatteryWarning,
        Battery,
        Bell,
        BookOpen,
        Bot,
        Building2,
        Calendar,
        CaseSensitive,
        ChartPie,
        Check,
        ChevronDown,
        ChevronLeft,
        ChevronRight,
        ChevronUp,
        ChevronsUpDown,
        CircleAlert,
        CircleCheck,
        CircleUser,
        CircleX,
        Copy,
        Cpu,
        Delete,
        EllipsisVertical,
        Ellipsis,
        ExternalLink,
        EyeOff,
        Eye,
        FileText,
        File,
        FolderClosed,
        FolderOpen,
        Folder,
        Frame,
        GalleryVerticalEnd,
        Globe,
        HardDrive,
        HeartOff,
        Heart,
        Inbox,
        Info,
        LayoutDashboard,
        LoaderCircle,
        Loader,
        Map,
        Maximize,
        MemoryStick,
        Menu,
        Mic,
        Minimize,
        Minus,
        Moon,
        Network,
        Palette,
        PanelBottomOpen,
        PanelBottom,
        PanelLeftClose,
        PanelLeftOpen,
        PanelLeft,
        PanelRightClose,
        PanelRightOpen,
        PanelRight,
        Pause,
        Play,
        Plus,
        Redo2,
        Redo,
        RefreshCw,
        Replace,
        RotateCw,
        Search,
        Settings2,
        Settings,
        SquareTerminal,
        Square,
        StarOff,
        Star,
        Sun,
        ThumbsDown,
        ThumbsUp,
        TriangleAlert,
        Undo2,
        Undo,
        User,
    ]
);

// These are lookup targets only, not additional public asset paths.
icon_assets!(
    Replacements,
    [
        ArrowDown,
        ArrowUp,
        CodeXml,
        Copy,
        Minus,
        MoveDiagonal2,
        Square,
        SquareDashedMousePointer,
        Star,
        X,
    ]
);

const ALIASES: [(&str, &str); 12] = [
    ("icons/close.svg", "icons/x.svg"),
    ("icons/dash.svg", "icons/minus.svg"),
    ("icons/github.svg", "icons/code-xml.svg"),
    (
        "icons/inspector.svg",
        "icons/square-dashed-mouse-pointer.svg",
    ),
    ("icons/resize-corner.svg", "icons/move-diagonal-2.svg"),
    ("icons/sort-ascending.svg", "icons/arrow-up.svg"),
    ("icons/sort-descending.svg", "icons/arrow-down.svg"),
    ("icons/star-fill.svg", "icons/star.svg"),
    ("icons/window-close.svg", "icons/x.svg"),
    ("icons/window-maximize.svg", "icons/square.svg"),
    ("icons/window-minimize.svg", "icons/minus.svg"),
    ("icons/window-restore.svg", "icons/copy.svg"),
];

pub(super) struct Icons;

impl AssetSource for Icons {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        let Some((_, target)) = ALIASES.iter().find(|(alias, _)| *alias == path) else {
            return Defaults.load(path);
        };
        let svg = Replacements.load(target)?;
        if path == "icons/star-fill.svg"
            && let Some(star) = &svg
        {
            // Preserve the rating control's filled state using Lucide's own star outline.
            static FILLED: OnceLock<String> = OnceLock::new();
            let filled = FILLED.get_or_init(|| {
                std::str::from_utf8(star)
                    .expect("Lucide star.svg is UTF-8")
                    .replacen(r#"fill="none""#, r#"fill="currentColor""#, 1)
            });
            return Ok(Some(Cow::Borrowed(filled.as_bytes())));
        }
        Ok(svg)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = Defaults.list(path)?;
        paths.extend(
            ALIASES
                .iter()
                .filter(|(alias, _)| alias.starts_with(path))
                .map(|&(alias, _)| SharedString::from(alias)),
        );
        paths.sort_unstable();
        Ok(paths)
    }
}
