//! Sessions SSH dans les onglets : émulation de terminal (vt100) et
//! conversion des touches en séquences.

use rackline_core::ssh::{Shell, ShellEvent};
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};

/// Requêtes auxquelles un terminal doit répondre. RouterOS (et d'autres)
/// interrogent le terminal à la connexion ; sans réponse, ils le croient
/// « bête » et coupent les couleurs.
const QUERIES: [(&[u8], Reply); 6] = [
    (b"\x1b[6n", Reply::Cursor),
    (b"\x1b[5n", Reply::Fixed(b"\x1b[0n")),
    (b"\x1b[c", Reply::Fixed(b"\x1b[?62;22c")),
    (b"\x1b[0c", Reply::Fixed(b"\x1b[?62;22c")),
    (b"\x1b[>c", Reply::Fixed(b"\x1b[>0;10;1c")),
    (b"\x1bZ", Reply::Fixed(b"\x1b[?62;22c")),
];

#[derive(Clone, Copy)]
enum Reply {
    /// Position du curseur, `ESC [ ligne ; colonne R`.
    Cursor,
    Fixed(&'static [u8]),
}

/// Passe `data` à l'émulateur et rend la réponse aux requêtes du terminal
/// (position du curseur, état, attributs), calculée au moment de chaque
/// requête.
pub fn process(parser: &mut vt100::Parser, data: &[u8]) -> Vec<u8> {
    let mut reply = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < data.len() {
        let found = (data[i] == 0x1b)
            .then(|| QUERIES.iter().find(|(q, _)| data[i..].starts_with(q)))
            .flatten();
        match found {
            Some((q, r)) => {
                parser.process(&data[start..i + q.len()]);
                match r {
                    Reply::Cursor => {
                        let (row, col) = parser.screen().cursor_position();
                        reply
                            .extend_from_slice(format!("\x1b[{};{}R", row + 1, col + 1).as_bytes());
                    }
                    Reply::Fixed(b) => reply.extend_from_slice(b),
                }
                i += q.len();
                start = i;
            }
            None => i += 1,
        }
    }
    parser.process(&data[start..]);
    reply
}

/// Session SSH affichée dans un onglet.
pub struct Term {
    pub shell: Option<Shell>,
    pub parser: vt100::Parser,
    /// Message de fin (« session terminée… »), s'il y en a un.
    pub ended: Option<String>,
}

impl Term {
    pub fn new(shell: Shell, cols: u16, rows: u16) -> Self {
        Self {
            shell: Some(shell),
            parser: vt100::Parser::new(rows.max(1), cols.max(1), 2000),
            ended: None,
        }
    }

    pub fn alive(&self) -> bool {
        self.ended.is_none()
    }

    /// Lit ce que le shell a envoyé. Rend `true` si l'écran a changé.
    pub fn pump(&mut self) -> bool {
        let Some(shell) = &mut self.shell else {
            return false;
        };
        let events = shell.drain();
        for e in &events {
            match e {
                ShellEvent::Data(d) => {
                    let reply = process(&mut self.parser, d);
                    if !reply.is_empty() {
                        shell.write(&reply);
                    }
                }
                ShellEvent::Closed(code) => {
                    self.ended = Some(match code {
                        Some(c) => format!("session terminée (code {c})"),
                        None => "session terminée".into(),
                    });
                }
            }
        }
        !events.is_empty()
    }

    pub fn send(&self, bytes: &[u8]) {
        if let (Some(s), true) = (&self.shell, self.alive()) {
            s.write(bytes);
        }
    }

    /// Adapte le pseudo-terminal à la zone d'affichage.
    pub fn resize(&mut self, cols: u16, rows: u16) {
        let (cols, rows) = (cols.max(1), rows.max(1));
        if self.parser.screen().size() != (rows, cols) {
            self.parser.set_size(rows, cols);
            if let Some(s) = &self.shell {
                s.resize(cols, rows);
            }
        }
    }
}

impl Drop for Term {
    fn drop(&mut self) {
        if let Some(s) = &self.shell {
            s.close();
        }
    }
}

/// Séquence à envoyer au shell pour une touche (`None` : rien à envoyer).
pub fn key_bytes(k: KeyEvent) -> Option<Vec<u8>> {
    let alt = k.modifiers.contains(KeyModifiers::ALT);
    let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
    let mut out: Vec<u8> = match k.code {
        KeyCode::Char(c) if ctrl => match c.to_ascii_lowercase() {
            c @ 'a'..='z' => vec![c as u8 - b'a' + 1],
            ' ' | '@' => vec![0],
            '[' => vec![0x1b],
            '\\' => vec![0x1c],
            ']' => vec![0x1d],
            _ => return None,
        },
        KeyCode::Char(c) => c.to_string().into_bytes(),
        KeyCode::Enter => b"\r".to_vec(),
        KeyCode::Backspace => vec![0x7f],
        KeyCode::Tab => b"\t".to_vec(),
        KeyCode::BackTab => b"\x1b[Z".to_vec(),
        KeyCode::Esc => vec![0x1b],
        KeyCode::Up => b"\x1b[A".to_vec(),
        KeyCode::Down => b"\x1b[B".to_vec(),
        KeyCode::Right => b"\x1b[C".to_vec(),
        KeyCode::Left => b"\x1b[D".to_vec(),
        KeyCode::Home => b"\x1b[H".to_vec(),
        KeyCode::End => b"\x1b[F".to_vec(),
        KeyCode::PageUp => b"\x1b[5~".to_vec(),
        KeyCode::PageDown => b"\x1b[6~".to_vec(),
        KeyCode::Delete => b"\x1b[3~".to_vec(),
        KeyCode::Insert => b"\x1b[2~".to_vec(),
        KeyCode::F(n @ 1..=4) => format!("\x1bO{}", (b'P' + n - 1) as char).into_bytes(),
        KeyCode::F(n @ 5..=12) => {
            const CODES: [u8; 8] = [15, 17, 18, 19, 20, 21, 23, 24];
            format!("\x1b[{}~", CODES[usize::from(n - 5)]).into_bytes()
        }
        _ => return None,
    };
    if alt {
        out.insert(0, 0x1b);
    }
    Some(out)
}

fn color(c: vt100::Color) -> Option<Color> {
    match c {
        vt100::Color::Default => None,
        vt100::Color::Idx(i) => Some(Color::Indexed(i)),
        vt100::Color::Rgb(r, g, b) => Some(Color::Rgb(r, g, b)),
    }
}

/// Dessine l'écran du terminal dans `area`.
pub fn render(screen: &vt100::Screen, area: Rect, buf: &mut Buffer) {
    let (crow, ccol) = screen.cursor_position();
    for row in 0..area.height {
        for col in 0..area.width {
            let Some(cell) = screen.cell(row, col) else {
                continue;
            };
            if cell.is_wide_continuation() {
                continue;
            }
            let mut style = Style::default();
            if let Some(fg) = color(cell.fgcolor()) {
                style = style.fg(fg);
            }
            if let Some(bg) = color(cell.bgcolor()) {
                style = style.bg(bg);
            }
            let mut m = Modifier::empty();
            if cell.bold() {
                m |= Modifier::BOLD;
            }
            if cell.italic() {
                m |= Modifier::ITALIC;
            }
            if cell.underline() {
                m |= Modifier::UNDERLINED;
            }
            let cursor = !screen.hide_cursor() && row == crow && col == ccol;
            if cell.inverse() != cursor {
                m |= Modifier::REVERSED;
            }
            let text = cell.contents();
            let c = &mut buf[(area.x + col, area.y + row)];
            c.set_symbol(if text.is_empty() { " " } else { &text });
            c.set_style(style.add_modifier(m));
        }
    }
}
