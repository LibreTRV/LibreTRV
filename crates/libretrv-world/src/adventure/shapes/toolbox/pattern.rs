//! Patterns of our own in the place of the pictures that the official generator reads from its
//! server's files: the client has none of them, and what the recordings show of them isn't copied
//! here. Each keeps its picture's rule and its spread, not its places, and each is the same in
//! every world: its draws are this file's.

use std::sync::LazyLock;

use super::detmath32::expf;
use crate::worldgen::mix;

/// The seed of every pattern's draws.
const SEED: u64 = 0x0B5E_55ED_0000_0000;

/// The `k`th draw of the pattern `salt`, in 0 to 1.
fn draw(salt: u64, k: u64) -> f64 {
    (mix(SEED ^ salt ^ mix(k)) >> 11) as f64 / (1u64 << 53) as f64
}

/// A picture that repeats every 1 along both axes, its values 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pattern {
    /// 8 by 6 flat-topped hexagons, each a sixth across and high and of one grey level.
    Hexagons,
    /// Ten round Gaussian hills.
    Lumps,
    /// A maze of 32 by 32 rooms.
    Passages,
}

impl Pattern {
    /// Its value at `(u, v)`.
    pub(crate) fn at(self, u: f32, v: f32) -> f32 {
        #[cfg(test)]
        if let Some(value) = measured::at(self, u, v) {
            return value;
        }
        match self {
            Self::Hexagons => HEXAGONS[hexagon(u, v)],
            Self::Lumps => lump(&*HILLS, u, v),
            Self::Passages => passage(u, v),
        }
    }
}

/// The official pictures as recorded ground shows them, for the check by hand that
/// `formula::tests` names: `TRV_LAND_COLUMNS`/pictures.txt, a line a picture: `hexagons` and its 48
/// levels in our order, `lumps` and three numbers a hill. It isn't in the repository.
#[cfg(test)]
mod measured {
    use super::*;

    struct Pictures {
        hexagons: Vec<f32>,
        hills: Vec<Hill>,
    }

    static PICTURES: LazyLock<Option<Pictures>> = LazyLock::new(|| {
        let folder = std::env::var_os("TRV_LAND_COLUMNS")?;
        let text = std::fs::read_to_string(std::path::Path::new(&folder).join("pictures.txt"));
        let line = |name: &str| -> Vec<f32> {
            let text = text.as_deref().unwrap();
            let line = text.lines().find_map(|line| line.strip_prefix(name));
            let words = line.unwrap().split_whitespace();
            words.map(|word| word.parse().unwrap()).collect()
        };
        let hills = line("lumps");
        let hill = |&[x, z, spread]: &[f32; 3]| Hill { at: [x, z], spread };
        Some(Pictures {
            hexagons: line("hexagons"),
            hills: hills.as_chunks().0.iter().map(hill).collect(),
        })
    });

    pub(super) fn at(pattern: Pattern, u: f32, v: f32) -> Option<f32> {
        let pictures = PICTURES.as_ref()?;
        match pattern {
            Pattern::Hexagons => Some(pictures.hexagons[hexagon(u, v)]),
            Pattern::Lumps => Some(lump(&pictures.hills, u, v)),
            Pattern::Passages => None,
        }
    }
}

const ACROSS: usize = 8;
const DOWN: usize = 6;

/// The hexagon that holds `(u, v)`: the one whose middle is nearest. The first column's middles
/// lie a twelfth in, a column is an eighth on, and every second one half a hexagon lower.
fn hexagon(u: f32, v: f32) -> usize {
    let along = (u - u.floor() - 1.0 / 12.0) * ACROSS as f32;
    let down = (v - v.floor()) * DOWN as f32;
    let first = along.floor() as i32;
    let middle = |column: i32| {
        let lower = if column & 1 == 0 { 0.0 } else { 0.5 };
        let row = (down - lower).round();
        // A column's distance counts sqrt(3)/2 of a row's in a regular hexagon.
        let (dx, dz) = ((along - column as f32) * 0.866_025_4, down - lower - row);
        (dx * dx + dz * dz, column, row as i32)
    };
    // The second column on can be the nearest at no point, nor the second before.
    let [a, b] = [middle(first), middle(first + 1)];
    let (_, column, row) = if b.0 < a.0 { b } else { a };
    column.rem_euclid(ACROSS as i32) as usize * DOWN + row.rem_euclid(DOWN as i32) as usize
}

/// The hexagons' levels: the spread of the recorded ground's 48, [`LEVELS`] of them, dealt out by
/// a shuffle of our own.
static HEXAGONS: LazyLock<[f32; ACROSS * DOWN]> = LazyLock::new(|| {
    let mut levels: [f32; ACROSS * DOWN] = std::array::from_fn(|k| {
        let share = (k as f32 + 0.5) / (ACROSS * DOWN) as f32;
        let next = SPREAD.partition_point(|&(at, _)| at < share);
        let ((a, low), (b, high)) = (SPREAD[next - 1], SPREAD[next]);
        let grey = low + (high - low) * (share - a) / (b - a);
        (grey * LEVELS).round() / LEVELS
    });
    for k in (1..levels.len()).rev() {
        // Under 48: the conversions are exact.
        levels.swap(k, (draw(1, k as u64) * (k + 1) as f64) as usize);
    }
    levels
});

/// How many levels lie between 0 and 1: 26 of them are taken.
const LEVELS: f32 = 29.0;

/// The levels that these shares of the recorded hexagons lie under.
const SPREAD: [(f32, f32); 7] = [
    (0.0, 0.03),
    (0.1, 0.2),
    (0.25, 0.36),
    (0.5, 0.58),
    (0.75, 0.76),
    (0.9, 0.86),
    (1.0, 0.95),
];

/// A hill: its middle and its spread (sigma), in shares of the picture.
struct Hill {
    at: [f32; 2],
    spread: f32,
}

/// The hills: as many as recorded, from as narrow to as wide, where our draws put them with as
/// much room between them.
static HILLS: LazyLock<[Hill; 10]> = LazyLock::new(|| {
    const ROOM: f32 = 0.16;
    let mut hills: Vec<Hill> = Vec::new();
    for k in 0.. {
        let at = [draw(2, 2 * k) as f32, draw(2, 2 * k + 1) as f32];
        if hills.iter().all(|hill| apart(hill.at, at) >= ROOM * ROOM) {
            let spread = 0.012 + 0.0023 * hills.len() as f32;
            hills.push(Hill { at, spread });
        }
        if hills.len() == 10 {
            break;
        }
    }
    hills
        .try_into()
        .unwrap_or_else(|_| unreachable!("ten hills"))
});

/// The squared distance between two points of the picture, over its edges where that is shorter.
fn apart(a: [f32; 2], b: [f32; 2]) -> f32 {
    let along = |axis: usize| {
        let d = a[axis] - b[axis];
        d - d.round()
    };
    along(0) * along(0) + along(1) * along(1)
}

/// The highest of `hills` at `(u, v)`: nothing past four times its spread.
fn lump(hills: &[Hill], u: f32, v: f32) -> f32 {
    let p = [u - u.floor(), v - v.floor()];
    (hills.iter())
        .map(|hill| apart(p, hill.at) / (2.0 * hill.spread * hill.spread))
        .filter(|&fall| fall < 8.0)
        .fold(0.0, |high, fall| f32::max(high, expf(-fall)))
}

/// The maze's rooms along an edge. A room, a link and a wall are each a square of half a room's
/// distance.
const ROOMS: usize = 32;

/// Of the links that a maze doesn't need, one in this many is open too: 53 % of all are, as
/// recorded.
const SPARE: u64 = 17;

/// Which links are open: of each room the one along u, then the one along v. A maze first, which
/// joins every room to every other, then some of the rest.
static LINKS: LazyLock<Vec<[bool; 2]>> = LazyLock::new(|| {
    const ALL: usize = ROOMS * ROOMS;
    let mut order: Vec<usize> = (0..2 * ALL).collect();
    for k in (1..order.len()).rev() {
        // Under 2048: the conversions are exact.
        order.swap(k, (draw(3, k as u64) * (k + 1) as f64) as usize);
    }
    let mut links = vec![[false; 2]; ALL];
    let mut joined: Vec<usize> = (0..ALL).collect();
    let root = |joined: &[usize], mut room: usize| {
        while joined[room] != room {
            room = joined[room];
        }
        room
    };
    for link in order {
        let (room, along) = (link / 2, link % 2);
        let (i, j) = (room / ROOMS, room % ROOMS);
        let beside = if along == 0 {
            (i + 1) % ROOMS * ROOMS + j
        } else {
            i * ROOMS + (j + 1) % ROOMS
        };
        let (a, b) = (root(&joined, room), root(&joined, beside));
        joined[a] = b;
        links[room][along] = a != b || mix(SEED ^ 4 ^ link as u64).is_multiple_of(SPARE);
    }
    links
});

/// How open the maze is at `(u, v)`: 1 in the middle of a room and of an open link, 0 in the middle
/// of a wall, and straight between the two.
fn passage(u: f32, v: f32) -> f32 {
    // The picture's squares, two a room, by their middles.
    let side = 2 * ROOMS as i32;
    let at = |v: f32| (v - v.floor()) * side as f32 - 0.5;
    let (x, z) = (at(u), at(v));
    let (i, j) = (x.floor(), z.floor());
    let square = |di: i32, dj: i32| {
        let [i, j] = [i as i32 + di, j as i32 + dj].map(|k| k.rem_euclid(side) as usize);
        let links = LINKS[i / 2 * ROOMS + j / 2];
        let open = match (i % 2, j % 2) {
            (0, 0) => true,
            (1, 0) => links[0],
            (0, 1) => links[1],
            _ => false,
        };
        if open { 1.0 } else { 0.0 }
    };
    let (tx, tz) = (x - i, z - j);
    let along = |dj: i32| square(0, dj) + (square(1, dj) - square(0, dj)) * tx;
    along(0) + (along(1) - along(0)) * tz
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every room is joined to every other, and as many links are open as recorded.
    #[test]
    fn passages_join_all_rooms() {
        let open = LINKS.iter().flatten().filter(|&&open| open).count();
        assert!((1_060..=1_110).contains(&open), "{open} of 2048");
        let mut seen = vec![false; ROOMS * ROOMS];
        let mut next = vec![0];
        while let Some(room) = next.pop() {
            if std::mem::replace(&mut seen[room], true) {
                continue;
            }
            let (i, j) = (room / ROOMS, room % ROOMS);
            let (back, left) = (
                (i + ROOMS - 1) % ROOMS * ROOMS + j,
                i * ROOMS + (j + ROOMS - 1) % ROOMS,
            );
            let ways = [
                (LINKS[room][0], (i + 1) % ROOMS * ROOMS + j),
                (LINKS[room][1], i * ROOMS + (j + 1) % ROOMS),
                (LINKS[back][0], back),
                (LINKS[left][1], left),
            ];
            next.extend(ways.iter().filter(|(open, _)| *open).map(|&(_, room)| room));
        }
        assert!(seen.iter().all(|&seen| seen));
        // A room's middle is open, a wall's closed.
        let tile = 1.0 / ROOMS as f32;
        assert_eq!(passage(tile * 5.25, tile * 9.25), 1.0);
        assert_eq!(passage(tile * 5.75, tile * 9.75), 0.0);
    }

    /// 48 hexagons of one size tile the picture, their levels spread as the recorded ones'.
    #[test]
    fn hexagons_tile_their_picture() {
        let mut held = [0u32; ACROSS * DOWN];
        const N: u32 = 480;
        for i in 0..N {
            for j in 0..N {
                let [u, v] = [i, j].map(|k| (k as f32 + 0.5) / N as f32);
                held[hexagon(u, v)] += 1;
                assert_eq!(hexagon(u, v), hexagon(u - 3.0, v + 2.0));
            }
        }
        let each = N * N / held.len() as u32;
        assert!(
            held.iter().all(|&n| n.abs_diff(each) < each / 20),
            "{held:?}"
        );
        let mut levels = *HEXAGONS;
        levels.sort_by(f32::total_cmp);
        assert!(levels[0] >= 9.0 / 255.0 - 0.01 && levels[47] <= 243.0 / 255.0 + 0.01);
        assert!((levels[24] - 0.58).abs() < 0.04);
        // The Blazing Emberlands' pillars are the six highest.
        assert_eq!(levels.iter().filter(|&&level| level >= 0.845).count(), 6);
        let mut kinds = levels.to_vec();
        kinds.dedup();
        assert!((22..=28).contains(&kinds.len()), "{} levels", kinds.len());
    }

    /// The hills cover the recorded ones' share of the picture.
    #[test]
    fn lumps_stand_apart() {
        const N: u32 = 300;
        let high = (0..N * N)
            .map(|k| [k / N, k % N].map(|v| v as f32 / N as f32))
            .filter(|&[u, v]| lump(&*HILLS, u, v) > 0.19)
            .count();
        let share = high as f64 / f64::from(N * N);
        assert!((0.045..0.07).contains(&share), "{share}");
    }
}
