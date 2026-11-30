//! What reaches the terminal: one snapshot per posture, and the guarantees
//! every drawn cell keeps.

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::widgets::{Block, Widget};
use std::time::Duration;
use tayassu_core::ProviderKind;
use tayassu_mascot::{
    Appearance, Armadillo, Coat, ColorMode, MAIN_COLUMNS, Mascot, Motion, Pigment, Posture,
    QUADRANTS, SPRITE_ROWS, SpriteSize,
};

/// When the trot snapshot is taken: its second frame, legs apart.
const TROT_AT: Duration = Duration::from_millis(100);
/// When the rolling snapshot is taken: halfway through the roll-in.
const ROLL_AT: Duration = Duration::from_millis(600);
/// Width that shows the main armadillo's whole roll-in.
const ROLL_TRACK: u16 = MAIN_COLUMNS + SpriteSize::Main.roll_in_columns();
/// A theme background, to see what is left untouched.
const THEME: Color = Color::Rgb(1, 2, 3);
/// Long enough to cross a roll-in and a whole idle loop.
const TIMELINE: Duration = Duration::from_millis(9_600);
/// Sampling step that visits every frame of every posture.
const TIMELINE_STEP: Duration = Duration::from_millis(20);

const TRUECOLOR: Mascot = Mascot::new(Motion::Full, ColorMode::TrueColor);

fn draw(mascot: Mascot, armadillo: &Armadillo, coat: Coat, now: Duration, width: u16) -> Buffer {
    let mut terminal =
        Terminal::new(TestBackend::new(width, SPRITE_ROWS)).expect("a test terminal");
    terminal
        .draw(|frame| frame.render_widget(mascot.widget(armadillo, coat, now), frame.area()))
        .expect("drawing");
    terminal.backend().buffer().clone()
}

/// Glyphs, then the foreground and background of each cell as pigment letters
/// (`.` where the terminal's own color shows).
fn picture(buffer: &Buffer) -> Vec<String> {
    let letter = |color: Color| {
        Pigment::ALL
            .into_iter()
            .find(|&pigment| {
                ColorMode::TrueColor.paint(Coat::natural().color_of(pigment)) == Some(color)
            })
            .map_or_else(
                || {
                    assert_eq!(color, Color::Reset, "a color outside the coat");
                    '.'
                },
                Pigment::letter,
            )
    };
    let area = buffer.area;
    (area.top()..area.bottom())
        .map(|y| {
            let cells = || (area.left()..area.right()).map(|x| &buffer[(x, y)]);
            let glyphs: String = cells().map(Cell::symbol).collect();
            let foreground: String = cells().map(|cell| letter(cell.fg)).collect();
            let background: String = cells().map(|cell| letter(cell.bg)).collect();
            format!("{glyphs}|{foreground}|{background}")
        })
        .collect()
}

fn snapshot(posture: Posture, now: Duration, width: u16) -> Vec<String> {
    let armadillo = Armadillo::new(SpriteSize::Main, posture);
    picture(&draw(TRUECOLOR, &armadillo, Coat::natural(), now, width))
}

#[test]
fn open_snapshot() {
    assert_eq!(snapshot(Posture::Open, Duration::ZERO, MAIN_COLUMNS), OPEN);
}

#[test]
fn ball_snapshot() {
    assert_eq!(snapshot(Posture::Ball, Duration::ZERO, MAIN_COLUMNS), BALL);
}

#[test]
fn peeking_snapshot() {
    assert_eq!(
        snapshot(Posture::Peeking, Duration::ZERO, MAIN_COLUMNS),
        PEEKING
    );
}

#[test]
fn trot_snapshot() {
    assert_eq!(snapshot(Posture::Trot, TROT_AT, MAIN_COLUMNS), TROT);
}

#[test]
fn rolling_snapshot() {
    assert_eq!(snapshot(Posture::Rolling, ROLL_AT, ROLL_TRACK), ROLLING);
}

/// Every frame an armadillo goes through, on both sizes.
fn timeline() -> impl Iterator<Item = (Armadillo, Duration)> {
    SpriteSize::ALL.into_iter().flat_map(|size| {
        Posture::ALL.into_iter().flat_map(move |posture| {
            let steps = TIMELINE.as_millis() / TIMELINE_STEP.as_millis();
            (0..u32::try_from(steps).expect("a short timeline"))
                .map(move |step| (Armadillo::new(size, posture), TIMELINE_STEP * step))
        })
    })
}

#[test]
fn every_drawn_cell_is_a_quadrant_block_over_the_theme_background() {
    let coat = Coat::companion(ProviderKind::Agy, 1);
    let own: Vec<Color> = Pigment::ALL
        .into_iter()
        .filter_map(|pigment| ColorMode::TrueColor.paint(coat.color_of(pigment)))
        .collect();
    let area = Rect::new(0, 0, ROLL_TRACK, SPRITE_ROWS);
    for (armadillo, now) in timeline() {
        let mut buffer = Buffer::empty(area);
        Block::new()
            .style(Style::new().bg(THEME))
            .render(area, &mut buffer);
        TRUECOLOR
            .widget(&armadillo, coat, now)
            .render(area, &mut buffer);
        for cell in &buffer.content {
            let glyph = cell.symbol().chars().next().expect("a glyph");
            assert!(QUADRANTS.contains(&glyph), "{glyph}");
            if glyph == ' ' {
                assert_eq!((cell.fg, cell.bg), (Color::Reset, THEME));
            } else {
                assert!(own.contains(&cell.fg), "{:?}", cell.fg);
                assert!(cell.bg == THEME || own.contains(&cell.bg), "{:?}", cell.bg);
            }
        }
    }
}

#[test]
fn palette_mode_uses_only_stable_palette_entries() {
    /// First palette entry that themes do not redefine.
    const FIRST_STABLE_INDEX: u8 = 16;
    let mascot = Mascot::new(Motion::Full, ColorMode::Ansi256);
    let armadillo = Armadillo::new(SpriteSize::Main, Posture::Open);
    let buffer = draw(
        mascot,
        &armadillo,
        Coat::natural(),
        Duration::ZERO,
        MAIN_COLUMNS,
    );
    for cell in &buffer.content {
        for color in [cell.fg, cell.bg] {
            assert!(
                matches!(color, Color::Reset | Color::Indexed(FIRST_STABLE_INDEX..)),
                "{color:?}"
            );
        }
    }
}

#[test]
fn monochrome_draws_a_carved_silhouette_without_any_color() {
    let mascot = Mascot::new(Motion::Full, ColorMode::Monochrome);
    let armadillo = Armadillo::new(SpriteSize::Main, Posture::Open);
    let buffer = draw(
        mascot,
        &armadillo,
        Coat::natural(),
        Duration::ZERO,
        MAIN_COLUMNS,
    );
    assert!(
        buffer
            .content
            .iter()
            .all(|cell| (cell.fg, cell.bg) == (Color::Reset, Color::Reset))
    );
    let glyphs: Vec<String> = picture(&buffer)
        .iter()
        .map(|line| line.split('|').next().unwrap_or_default().to_owned())
        .collect();
    assert_eq!(glyphs, MONOCHROME_OPEN);
}

#[test]
fn still_motion_draws_the_final_pose_whatever_the_time() {
    for motion in [Motion::Reduced, Motion::Off] {
        let mascot = Mascot::new(motion, ColorMode::TrueColor);
        for (posture, expected) in [
            (Posture::Open, OPEN),
            (Posture::Trot, OPEN),
            (Posture::Rolling, OPEN),
            (Posture::Ball, BALL),
            (Posture::Peeking, PEEKING),
        ] {
            let armadillo = Armadillo::new(SpriteSize::Main, posture);
            for now in [Duration::ZERO, TROT_AT, ROLL_AT] {
                let buffer = draw(mascot, &armadillo, Coat::natural(), now, MAIN_COLUMNS);
                assert_eq!(picture(&buffer), expected, "{motion} {posture:?} {now:?}");
                assert_eq!(mascot.next_change([&armadillo], now), None);
            }
        }
    }
}

#[test]
fn text_only_shows_the_state_in_words_and_never_wakes_the_host() {
    let mascot = Mascot {
        appearance: Appearance::TextOnly,
        ..TRUECOLOR
    };
    for posture in Posture::ALL {
        let armadillo = Armadillo::new(SpriteSize::Companion, posture);
        let buffer = draw(mascot, &armadillo, Coat::natural(), TROT_AT, MAIN_COLUMNS);
        let text: String = buffer.content.iter().map(Cell::symbol).collect();
        assert_eq!(text.trim_end(), posture.label());
        assert_eq!(mascot.next_change([&armadillo], TROT_AT), None);
    }
}

#[test]
fn a_group_wakes_for_its_earliest_change_only() {
    let resting = Armadillo::new(SpriteSize::Main, Posture::Ball);
    let open = Armadillo::new(SpriteSize::Companion, Posture::Open);
    let probing = Armadillo::new(SpriteSize::Companion, Posture::Trot);
    let now = Duration::from_millis(30);
    assert_eq!(TRUECOLOR.next_change([&resting], now), None);
    assert_eq!(
        TRUECOLOR.next_change([&resting, &open, &probing], now),
        probing.next_change(now)
    );
    assert_eq!(TRUECOLOR.next_change([], now), None);
}

#[test]
fn drawing_is_clipped_to_the_area_and_the_buffer() {
    let armadillo = Armadillo::new(SpriteSize::Main, Posture::Rolling);
    let buffer_area = Rect::new(0, 0, MAIN_COLUMNS, SPRITE_ROWS);
    for area in [
        Rect::new(0, 0, 0, 0),
        Rect::new(0, 0, 1, 1),
        Rect::new(5, 2, u16::MAX - 5, u16::MAX - 2),
        Rect::new(MAIN_COLUMNS, SPRITE_ROWS, 4, 4),
    ] {
        for (_, now) in timeline().take(100) {
            let mut buffer = Buffer::empty(buffer_area);
            TRUECOLOR
                .widget(&armadillo, Coat::natural(), now)
                .render(area, &mut buffer);
        }
    }
}

#[rustfmt::skip]
const OPEN: [&str; 4] = [
    "     ▄▄▀▜▛▀▜█▄   |.....HHHAAHAHH...|.......AGGAG.....",
    "   █▄█▐█▌▐█▌███▄ |...EHHGAGGAGAAAA.|......A.AA.A.....",
    " ▄▄▀█▀▙█▟▙█▟████▄|.HOHFHAAAAAAAAAAK|..HF.KG.GG.G.....",
    "▀▀▀ ▄▀▀     ██▄ ▀|PFF.CKK.....KKK.K|.....C...........",
];
#[rustfmt::skip]
const BALL: [&str; 4] = [
    "     ▄▟█▄█▟▄     |.....AAAGAGA.....|........A.A......",
    "    ▟██▜█████    |....HHHAGAGAA....|....A..H.........",
    "    █▀▄██████    |....AHEAGAGAA....|.....EH..........",
    "    ▝▀▀█▀█▀▀▘    |....AEEAGAGAA....|......A.A.A......",
];
#[rustfmt::skip]
const PEEKING: [&str; 4] = [
    "      ▄▄▄▄▄      |......HHHHH......|.................",
    "   ▄█▀█▌▐█▌█▀▄   |...HEHAGGAGAHA...|.....A.AA.A.A....",
    " ▄▄▀███▌▐█▌███   |.HOHAAAGGAGAAA...|..HF...AA.A......",
    "▀▀▀▀▀▀█▟▙█▟▀▀    |PFFFAAAAAAAAA....|..CC...GG.G......",
];
#[rustfmt::skip]
const TROT: [&str; 4] = [
    "     ▄▄▀▜▛▀▜█▄   |.....HHHAAHAHH...|.......AGGAG.....",
    "   █▄█▐█▌▐█▌███▄ |...EHHGAGGAGAAAA.|......A.AA.A.....",
    " ▄▄▀█▀▙█▟▙█▟████▄|.HOHFHAAAAAAAAAAK|..HF.KG.GG.G.....",
    "▀▀▀▀ ▄▀▀     ██▄ |PFFF.CKK.....KKK.|......C..........",
];
#[rustfmt::skip]
const ROLLING: [&str; 4] = [
    "          ▗▄▜▛▜▛▄▖                        |..........AGAAAAEA........................|............GGGE..........................",
    "         ▐█▐▌▐▌▙▀▜▌                       |.........AAGGGGAEAA.......................|...........AAAAEHH........................",
    "         ▐█▐▌▐▌███▌                       |.........AAGGGGHHHH.......................|...........AAAA...........................",
    "          ▀▙▟▙▟█▛▀                        |..........AAAAAAAA........................|...........GGGG...........................",
];
#[rustfmt::skip]
const MONOCHROME_OPEN: [&str; 4] = [
    "     ▄▄█▜▛█▜█▄   ",
    "   █▄█▌█▐▌█▐███▄ ",
    " ▄▀███▙█▟▙█▟████▄",
    "▀▀▀ ▄█▀     ██▄ ▀",
];
