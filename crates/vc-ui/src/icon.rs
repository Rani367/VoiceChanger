//! Icons: 24-unit stroked paths, rasterised at the exact size they are shown.
//! Shapes follow Lucide (ISC, see assets/LICENSE-LUCIDE) so they share one hand.

/// An SVG path on a 24 by 24 grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Icon {
    pub path: &'static str,
    pub filled: bool,
}

const fn line(path: &'static str) -> Icon {
    Icon { path, filled: false }
}
const fn solid(path: &'static str) -> Icon {
    Icon { path, filled: true }
}

pub const STOP: Icon = solid("M8 5h8a3 3 0 0 1 3 3v8a3 3 0 0 1-3 3H8a3 3 0 0 1-3-3V8a3 3 0 0 1 3-3z");
pub const PLAY: Icon =
    solid("M7 5.2v13.6a1.4 1.4 0 0 0 2.15 1.18l10.6-6.8a1.4 1.4 0 0 0 0-2.36l-10.6-6.8A1.4 1.4 0 0 0 7 5.2z");
pub const PAUSE: Icon = solid("M7 5h2.5v14H7zM14.5 5h2.5v14h-2.5z");
pub const HEADPHONES: Icon = line(
    "M3 14h3a2 2 0 0 1 2 2v3a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-7a9 9 0 0 1 18 0v7a2 2 0 0 1-2 2h-1a2 2 0 0 1-2-2v-3a2 2 0 0 1 2-2h3",
);
pub const SLIDERS: Icon = line("M10 5H3M12 19H3M14 3v4M16 17v4M21 12h-9M21 19h-5M21 5h-7M8 10v4M8 12H3");
pub const MIC: Icon = line("M12 19v3M19 10v2a7 7 0 0 1-14 0v-2M12 2a3 3 0 0 1 3 3v7a3 3 0 0 1-6 0V5a3 3 0 0 1 3-3z");
pub const MIC_OFF: Icon = line(
    "M12 19v3M15 9.34V5a3 3 0 0 0-5.68-1.33M16.95 16.95A7 7 0 0 1 5 12v-2M18.89 13.23A7 7 0 0 0 19 12v-2M2 2l20 20M9 9v3a3 3 0 0 0 5.12 2.12",
);
pub const CLOSE: Icon = line("M18 6 6 18M6 6l12 12");
pub const SEARCH: Icon = line("M19 11a8 8 0 1 1-16 0a8 8 0 0 1 16 0zM21 21l-4.3-4.3");
pub const CHECK: Icon = line("M20 6 9 17l-5-5");
pub const PLUS: Icon = line("M5 12h14M12 5v14");
pub const CHEVRON_DOWN: Icon = line("M6 9l6 6l6-6");
pub const CHEVRON_RIGHT: Icon = line("M9 18l6-6l-6-6");
pub const HEART: Icon = line(
    "M19 14c1.49-1.46 3-3.21 3-5.5A5.5 5.5 0 0 0 16.5 3c-1.76 0-3 .5-4.5 2c-1.5-1.5-2.74-2-4.5-2A5.5 5.5 0 0 0 2 8.5c0 2.3 1.5 4.05 3 5.5l7 7z",
);
pub const HEART_FILLED: Icon = solid(HEART.path);
pub const UPLOAD: Icon = line("M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4M17 8l-5-5l-5 5M12 3v12");
pub const DOWNLOAD: Icon = line("M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4M7 10l5 5l5-5M12 15V3");
pub const POWER: Icon = line("M12 2v10M18.4 6.6a9 9 0 1 1-12.77 .04");
pub const VOLUME: Icon =
    line("M11 4.7L6.5 8.5H3a1 1 0 0 0-1 1v5a1 1 0 0 0 1 1h3.5l4.5 3.8zM16 9a5 5 0 0 1 0 6M19.4 5.6a9 9 0 0 1 0 12.8");
pub const RESET: Icon = line("M3 12a9 9 0 1 0 9-9a9.75 9.75 0 0 0-6.74 2.74L3 8M3 3v5h5");
pub const INFO: Icon = line("M22 12a10 10 0 1 1-20 0a10 10 0 0 1 20 0zM12 16v-4M12 8h.01");
pub const WARNING: Icon =
    line("M10.3 3.9L1.9 18a2 2 0 0 0 1.7 3h16.9a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0zM12 9v4M12 17h.01");
pub const FILE_AUDIO: Icon =
    line("M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8zM14 2v6h6M8 13v3M11 12v5M14 13.5v2");
pub const KEYBOARD: Icon = line(
    "M4 5h16a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2zM6.5 9h.01M10 9h.01M14 9h.01M17.5 9h.01M8 12h.01M12 12h.01M16 12h.01M7.5 15.5h9",
);
pub const WAVES: Icon = line("M2 10v3M6 6v11M10 3v18M14 8v7M18 5v13M22 10v3");
pub const TRASH: Icon = line("M3 6h18M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2M10 11v6M14 11v6");
pub const REPEAT: Icon = line("M17 2l4 4l-4 4M3 11v-1a4 4 0 0 1 4-4h14M7 22l-4-4l4-4M21 13v1a4 4 0 0 1-4 4H3");
pub const FOLDER: Icon = line("M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2z");
pub const HISTORY: Icon = line("M3 12a9 9 0 1 0 9-9a9.75 9.75 0 0 0-6.74 2.74L3 8M3 3v5h5M12 7v5l4 2");
pub const PENCIL: Icon = line("M21.17 6.81a1 1 0 0 0-3.99-3.99L3.84 16.17a2 2 0 0 0-.5.83l-1.32 4.35a.5.5 0 0 0 .62.62l4.35-1.32a2 2 0 0 0 .83-.5zM15 5l4 4");
pub const PERSON: Icon = line("M19 21v-2a4 4 0 0 0-4-4H9a4 4 0 0 0-4 4v2M16 7a4 4 0 1 1-8 0a4 4 0 0 1 8 0z");
pub const SHIELD: Icon = line("M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z");
pub const RECORD: Icon = solid("M19 12a7 7 0 1 1-14 0a7 7 0 0 1 14 0z");
/// Windows caption glyphs, drawn on the same grid.
pub const WIN_MINIMIZE: Icon = line("M5 12h14");
pub const WIN_MAXIMIZE: Icon = line(
    "M6.5 5h11a1.5 1.5 0 0 1 1.5 1.5v11a1.5 1.5 0 0 1-1.5 1.5h-11a1.5 1.5 0 0 1-1.5-1.5v-11a1.5 1.5 0 0 1 1.5-1.5z",
);
pub const WIN_RESTORE: Icon =
    line("M6.5 8.5h7a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2h-7a2 2 0 0 1-2-2v-7a2 2 0 0 1 2-2zM9 5h7a3 3 0 0 1 3 3v7");
