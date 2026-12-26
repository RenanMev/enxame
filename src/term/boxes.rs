//! Bordas e blocos desenhados à mão. Vindos da fonte, eles deixariam frestas
//! entre uma célula e outra.

use gpui::{fill, point, px, size, Bounds, Hsla, PathBuilder, Pixels, Window};

/// Espessura de cada braço a partir do centro: esquerda, cima, direita, baixo.
fn arms(c: char) -> Option<[u8; 4]> {
    Some(match c {
        '─' | '╌' | '┄' | '┈' => [1, 0, 1, 0],
        '━' | '╍' | '┅' | '┉' => [2, 0, 2, 0],
        '│' | '╎' | '┆' | '┊' => [0, 1, 0, 1],
        '┃' | '╏' | '┇' | '┋' => [0, 2, 0, 2],
        '┌' => [0, 0, 1, 1],
        '┐' => [1, 0, 0, 1],
        '└' => [0, 1, 1, 0],
        '┘' => [1, 1, 0, 0],
        '├' => [0, 1, 1, 1],
        '┤' => [1, 1, 0, 1],
        '┬' => [1, 0, 1, 1],
        '┴' => [1, 1, 1, 0],
        '┼' => [1, 1, 1, 1],
        '┏' => [0, 0, 2, 2],
        '┓' => [2, 0, 0, 2],
        '┗' => [0, 2, 2, 0],
        '┛' => [2, 2, 0, 0],
        '┣' => [0, 2, 2, 2],
        '┫' => [2, 2, 0, 2],
        '┳' => [2, 0, 2, 2],
        '┻' => [2, 2, 2, 0],
        '╋' => [2, 2, 2, 2],
        '╴' => [1, 0, 0, 0],
        '╵' => [0, 1, 0, 0],
        '╶' => [0, 0, 1, 0],
        '╷' => [0, 0, 0, 1],
        '╸' => [2, 0, 0, 0],
        '╹' => [0, 2, 0, 0],
        '╺' => [0, 0, 2, 0],
        '╻' => [0, 0, 0, 2],
        _ => return None,
    })
}

/// Retângulos em oitavos de célula: x, y, largura, altura.
fn block(c: char) -> Option<Vec<[f32; 4]>> {
    let n = c as u32;
    Some(match c {
        '▀' => vec![[0., 0., 8., 4.]],
        '▁'..='█' => {
            let h = (n - 0x2580) as f32;
            vec![[0., 8. - h, 8., h]]
        }
        '▉'..='▏' => vec![[0., 0., 8. - (n - 0x2588) as f32, 8.]],
        '▐' => vec![[4., 0., 4., 8.]],
        '▔' => vec![[0., 0., 8., 1.]],
        '▕' => vec![[7., 0., 1., 8.]],
        '▖'..='▟' => {
            // Bits: superior esquerdo, superior direito, inferior esquerdo, inferior direito.
            let mask =
                [0b0010, 0b0001, 0b1000, 0b1011, 0b1001, 0b1110, 0b1101, 0b0100, 0b0110, 0b0111]
                    [(n - 0x2596) as usize];
            [(8, 0., 0.), (4, 4., 0.), (2, 0., 4.), (1, 4., 4.)]
                .into_iter()
                .filter(|(bit, ..)| mask & bit != 0)
                .map(|(_, x, y)| [x, y, 4., 4.])
                .collect()
        }
        _ => return None,
    })
}

pub fn is_drawn(c: char) -> bool {
    ('\u{2500}'..='\u{259f}').contains(&c)
        && (arms(c).is_some() || block(c).is_some() || matches!(c, '╭'..='╰' | '░'..='▓'))
}

pub fn paint(c: char, cell: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let scale = window.scale_factor();
    let snap = |v: Pixels| px((f32::from(v) * scale).round() / scale);
    let (x0, y0) = (snap(cell.left()), snap(cell.top()));
    let (x1, y1) = (snap(cell.right()), snap(cell.bottom()));
    let mut rect = |l: Pixels, t: Pixels, r: Pixels, b: Pixels, color: Hsla| {
        if r > l && b > t {
            window.paint_quad(fill(Bounds::new(point(l, t), size(r - l, b - t)), color));
        }
    };

    if let Some(alpha) = match c {
        '░' => Some(0.25),
        '▒' => Some(0.5),
        '▓' => Some(0.75),
        _ => None,
    } {
        rect(x0, y0, x1, y1, color.opacity(alpha));
        return;
    }
    if let Some(parts) = block(c) {
        for [x, y, w, h] in parts {
            let at = |v: f32| snap(x0 + (x1 - x0) * (v / 8.));
            let down = |v: f32| snap(y0 + (y1 - y0) * (v / 8.));
            rect(at(x), down(y), at(x + w), down(y + h), color);
        }
        return;
    }

    let thin = px((scale.round().max(1.)) / scale);
    let (cx, cy) = (snap((x0 + x1 - thin) / 2.), snap((y0 + y1 - thin) / 2.));

    if let Some([left, up, right, down]) = arms(c) {
        let t = |w: u8| if w == 2 { thin * 2. } else { thin };
        let v = t(up.max(down));
        let h = t(left.max(right));
        if left > 0 {
            rect(x0, cy, cx + v, cy + t(left), color);
        }
        if right > 0 {
            rect(cx, cy, x1, cy + t(right), color);
        }
        if up > 0 {
            rect(cx, y0, cx + t(up), cy + h, color);
        }
        if down > 0 {
            rect(cx, cy, cx + t(down), y1, color);
        }
        return;
    }

    // Cantos arredondados: curva no meio e retas até a borda da célula.
    let (mx, my) = (cx + thin / 2., cy + thin / 2.);
    let r = (x1 - x0) / 2.;
    let (dx, dy) = match c {
        '╭' => (1., 1.),
        '╮' => (-1., 1.),
        '╯' => (-1., -1.),
        _ => (1., -1.),
    };
    if dy > 0. {
        rect(cx, my + r, cx + thin, y1, color);
    } else {
        rect(cx, y0, cx + thin, my - r, color);
    }
    let mut path = PathBuilder::stroke(thin);
    path.move_to(point(mx, my + r * dy));
    path.curve_to(point(mx + r * dx, my), point(mx, my));
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn covers_what_agents_draw() {
        for c in "─│╭╮╰╯├┤┼━┃▀▄█▌▐░▒▓▖▗▘▙▚▛▜▝▞▟▁▏".chars()
        {
            assert!(is_drawn(c), "{c}");
        }
        assert!(!is_drawn('a') && !is_drawn('╱'));
        assert_eq!(block('█').unwrap(), vec![[0., 0., 8., 8.]]);
        assert_eq!(block('▌').unwrap(), vec![[0., 0., 4., 8.]]);
        assert_eq!(block('▛').unwrap().len(), 3);
    }
}
