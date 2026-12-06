use material_colors::color::Rgb;
use material_colors::hct::Hct;
use std::collections::HashMap;

const INDEX_BITS: usize = 5;
const INDEX_COUNT: usize = (1 << INDEX_BITS) + 1;
const TOTAL_SIZE: usize = INDEX_COUNT * INDEX_COUNT * INDEX_COUNT;
const MAX_COLORS: usize = 256;
const MAX_ITERATIONS: usize = 10;
const MIN_DELTA_E: f64 = 3.0;
const SEED: u64 = 0x42688;
const WHITE_POINT: [f64; 3] = [95.047, 100.0, 108.883];

pub fn celebi(pixels: &[u32], max_colors: usize) -> Vec<(u32, u32)> {
    let max_colors = max_colors.min(MAX_COLORS);
    let mut starting = Vec::new();
    for color in wu(pixels, max_colors) {
        if !starting.contains(&color) {
            starting.push(color);
        }
    }
    wsmeans(pixels, &starting, max_colors)
}

struct JavaRandom {
    state: u64,
}

impl JavaRandom {
    const MASK: u64 = (1 << 48) - 1;

    fn new(seed: u64) -> Self {
        JavaRandom {
            state: (seed ^ 0x5DEECE66D) & Self::MASK,
        }
    }

    fn next_bits(&mut self, bits: u32) -> u32 {
        self.state = self.state.wrapping_mul(0x5DEECE66D).wrapping_add(0xB) & Self::MASK;
        (self.state >> (48 - bits)) as u32
    }

    fn next_int(&mut self, bound: u32) -> u32 {
        if bound.is_power_of_two() {
            return ((bound as u64 * self.next_bits(31) as u64) >> 31) as u32;
        }
        loop {
            let bits = self.next_bits(31);
            let value = bits % bound;
            if bits - value + (bound - 1) < 1 << 31 {
                return value;
            }
        }
    }
}

fn red(argb: u32) -> i32 {
    ((argb & 0x00ff0000) >> 16) as i32
}

fn green(argb: u32) -> i32 {
    ((argb & 0x0000ff00) >> 8) as i32
}

fn blue(argb: u32) -> i32 {
    (argb & 0x000000ff) as i32
}

fn argb_from_rgb(red: i32, green: i32, blue: i32) -> u32 {
    0xFF000000
        | (((red & 0xff) as u32) << 16)
        | (((green & 0xff) as u32) << 8)
        | (blue & 0xff) as u32
}

fn linearized(component: i32) -> f64 {
    let normalized = component as f64 / 255.0;
    if normalized <= 0.040449936 {
        normalized / 12.92 * 100.0
    } else {
        ((normalized + 0.055) / 1.055).powf(2.4) * 100.0
    }
}

fn delinearized(component: f64) -> i32 {
    let normalized = component / 100.0;
    let delinearized = if normalized <= 0.0031308 {
        normalized * 12.92
    } else {
        1.055 * normalized.powf(1.0 / 2.4) - 0.055
    };
    ((delinearized * 255.0).round() as i32).clamp(0, 255)
}

#[derive(Clone, Copy, Default)]
struct Lab {
    l: f64,
    a: f64,
    b: f64,
}

impl Lab {
    fn delta_e(&self, other: &Lab) -> f64 {
        let (l, a, b) = (self.l - other.l, self.a - other.a, self.b - other.b);
        l * l + a * a + b * b
    }
}

fn lab_from_int(argb: u32) -> Lab {
    let (red_l, green_l, blue_l) = (
        linearized(red(argb)),
        linearized(green(argb)),
        linearized(blue(argb)),
    );
    let x = 0.41233895 * red_l + 0.35762064 * green_l + 0.18051042 * blue_l;
    let y = 0.2126 * red_l + 0.7152 * green_l + 0.0722 * blue_l;
    let z = 0.01932141 * red_l + 0.11916382 * green_l + 0.95034478 * blue_l;
    let e = 216.0 / 24389.0;
    let kappa = 24389.0 / 27.0;
    let f = |normalized: f64| {
        if normalized > e {
            normalized.powf(1.0 / 3.0)
        } else {
            (kappa * normalized + 16.0) / 116.0
        }
    };
    let fy = f(y / WHITE_POINT[1]);
    let fx = f(x / WHITE_POINT[0]);
    let fz = f(z / WHITE_POINT[2]);
    Lab {
        l: 116.0 * fy - 16.0,
        a: 500.0 * (fx - fy),
        b: 200.0 * (fy - fz),
    }
}

fn int_from_lab(lab: Lab) -> u32 {
    let e = 216.0 / 24389.0;
    let kappa = 24389.0 / 27.0;
    let inverse = |ft: f64| {
        let cubed = ft * ft * ft;
        if cubed > e {
            cubed
        } else {
            (116.0 * ft - 16.0) / kappa
        }
    };
    let fy = (lab.l + 16.0) / 116.0;
    let fx = lab.a / 500.0 + fy;
    let fz = fy - lab.b / 200.0;
    let x = inverse(fx) * WHITE_POINT[0];
    let y = inverse(fy) * WHITE_POINT[1];
    let z = inverse(fz) * WHITE_POINT[2];
    let r = 3.2413774792388685 * x - 1.5376652402851851 * y - 0.49885366846268053 * z;
    let g = -0.9691452513005321 * x + 1.8758853451067872 * y + 0.04156585616912061 * z;
    let b = 0.05562093689691305 * x - 0.20395524564742123 * y + 1.0571799111220335 * z;
    argb_from_rgb(delinearized(r), delinearized(g), delinearized(b))
}

#[derive(Clone, Copy, Default)]
struct Cube {
    r0: usize,
    r1: usize,
    g0: usize,
    g1: usize,
    b0: usize,
    b1: usize,
    vol: i64,
}

#[derive(Clone, Copy, PartialEq)]
enum Direction {
    Red,
    Green,
    Blue,
}

fn index(r: usize, g: usize, b: usize) -> usize {
    (r << (INDEX_BITS * 2)) + (r << (INDEX_BITS + 1)) + (g << INDEX_BITS) + r + g + b
}

struct Moments {
    weights: Vec<i64>,
    red: Vec<i64>,
    green: Vec<i64>,
    blue: Vec<i64>,
    squares: Vec<f64>,
}

fn top(cube: &Cube, direction: Direction, position: usize, moment: &[i64]) -> i64 {
    match direction {
        Direction::Red => {
            moment[index(position, cube.g1, cube.b1)]
                - moment[index(position, cube.g1, cube.b0)]
                - moment[index(position, cube.g0, cube.b1)]
                + moment[index(position, cube.g0, cube.b0)]
        }
        Direction::Green => {
            moment[index(cube.r1, position, cube.b1)]
                - moment[index(cube.r1, position, cube.b0)]
                - moment[index(cube.r0, position, cube.b1)]
                + moment[index(cube.r0, position, cube.b0)]
        }
        Direction::Blue => {
            moment[index(cube.r1, cube.g1, position)]
                - moment[index(cube.r1, cube.g0, position)]
                - moment[index(cube.r0, cube.g1, position)]
                + moment[index(cube.r0, cube.g0, position)]
        }
    }
}

fn bottom(cube: &Cube, direction: Direction, moment: &[i64]) -> i64 {
    match direction {
        Direction::Red => {
            -moment[index(cube.r0, cube.g1, cube.b1)]
                + moment[index(cube.r0, cube.g1, cube.b0)]
                + moment[index(cube.r0, cube.g0, cube.b1)]
                - moment[index(cube.r0, cube.g0, cube.b0)]
        }
        Direction::Green => {
            -moment[index(cube.r1, cube.g0, cube.b1)]
                + moment[index(cube.r1, cube.g0, cube.b0)]
                + moment[index(cube.r0, cube.g0, cube.b1)]
                - moment[index(cube.r0, cube.g0, cube.b0)]
        }
        Direction::Blue => {
            -moment[index(cube.r1, cube.g1, cube.b0)]
                + moment[index(cube.r1, cube.g0, cube.b0)]
                + moment[index(cube.r0, cube.g1, cube.b0)]
                - moment[index(cube.r0, cube.g0, cube.b0)]
        }
    }
}

fn volume(cube: &Cube, moment: &[i64]) -> i64 {
    moment[index(cube.r1, cube.g1, cube.b1)]
        - moment[index(cube.r1, cube.g1, cube.b0)]
        - moment[index(cube.r1, cube.g0, cube.b1)]
        + moment[index(cube.r1, cube.g0, cube.b0)]
        - moment[index(cube.r0, cube.g1, cube.b1)]
        + moment[index(cube.r0, cube.g1, cube.b0)]
        + moment[index(cube.r0, cube.g0, cube.b1)]
        - moment[index(cube.r0, cube.g0, cube.b0)]
}

fn variance(cube: &Cube, moments: &Moments) -> f64 {
    let dr = volume(cube, &moments.red) as f64;
    let dg = volume(cube, &moments.green) as f64;
    let db = volume(cube, &moments.blue) as f64;
    let m = &moments.squares;
    let xx = m[index(cube.r1, cube.g1, cube.b1)]
        - m[index(cube.r1, cube.g1, cube.b0)]
        - m[index(cube.r1, cube.g0, cube.b1)]
        + m[index(cube.r1, cube.g0, cube.b0)]
        - m[index(cube.r0, cube.g1, cube.b1)]
        + m[index(cube.r0, cube.g1, cube.b0)]
        + m[index(cube.r0, cube.g0, cube.b1)]
        - m[index(cube.r0, cube.g0, cube.b0)];
    let hypotenuse = dr * dr + dg * dg + db * db;
    xx - hypotenuse / volume(cube, &moments.weights) as f64
}

fn maximize(
    cube: &Cube,
    direction: Direction,
    first: usize,
    last: usize,
    whole: [i64; 4],
    moments: &Moments,
) -> (f64, i64) {
    let bottom_r = bottom(cube, direction, &moments.red);
    let bottom_g = bottom(cube, direction, &moments.green);
    let bottom_b = bottom(cube, direction, &moments.blue);
    let bottom_w = bottom(cube, direction, &moments.weights);
    let [whole_w, whole_r, whole_g, whole_b] = whole;
    let mut max = 0.0;
    let mut cut = -1;
    for position in first..last {
        let mut half_r = bottom_r + top(cube, direction, position, &moments.red);
        let mut half_g = bottom_g + top(cube, direction, position, &moments.green);
        let mut half_b = bottom_b + top(cube, direction, position, &moments.blue);
        let mut half_w = bottom_w + top(cube, direction, position, &moments.weights);
        if half_w == 0 {
            continue;
        }
        let mut temp = (half_r as f64 * half_r as f64
            + half_g as f64 * half_g as f64
            + half_b as f64 * half_b as f64)
            / half_w as f64;
        half_r = whole_r - half_r;
        half_g = whole_g - half_g;
        half_b = whole_b - half_b;
        half_w = whole_w - half_w;
        if half_w == 0 {
            continue;
        }
        temp += (half_r as f64 * half_r as f64
            + half_g as f64 * half_g as f64
            + half_b as f64 * half_b as f64)
            / half_w as f64;
        if temp > max {
            max = temp;
            cut = position as i64;
        }
    }
    (max, cut)
}

fn cut(first: &mut Cube, second: &mut Cube, moments: &Moments) -> bool {
    let whole = [
        volume(first, &moments.weights),
        volume(first, &moments.red),
        volume(first, &moments.green),
        volume(first, &moments.blue),
    ];
    let (max_r, cut_r) = maximize(
        first,
        Direction::Red,
        first.r0 + 1,
        first.r1,
        whole,
        moments,
    );
    let (max_g, cut_g) = maximize(
        first,
        Direction::Green,
        first.g0 + 1,
        first.g1,
        whole,
        moments,
    );
    let (max_b, cut_b) = maximize(
        first,
        Direction::Blue,
        first.b0 + 1,
        first.b1,
        whole,
        moments,
    );
    let direction = if max_r >= max_g && max_r >= max_b {
        if cut_r < 0 {
            return false;
        }
        Direction::Red
    } else if max_g >= max_r && max_g >= max_b {
        Direction::Green
    } else {
        Direction::Blue
    };
    second.r1 = first.r1;
    second.g1 = first.g1;
    second.b1 = first.b1;
    match direction {
        Direction::Red => {
            first.r1 = cut_r as usize;
            second.r0 = first.r1;
            second.g0 = first.g0;
            second.b0 = first.b0;
        }
        Direction::Green => {
            second.r0 = first.r0;
            first.g1 = cut_g as usize;
            second.g0 = first.g1;
            second.b0 = first.b0;
        }
        Direction::Blue => {
            second.r0 = first.r0;
            second.g0 = first.g0;
            first.b1 = cut_b as usize;
            second.b0 = first.b1;
        }
    }
    let size =
        |cube: &Cube| ((cube.r1 - cube.r0) * (cube.g1 - cube.g0) * (cube.b1 - cube.b0)) as i64;
    first.vol = size(first);
    second.vol = size(second);
    true
}

fn wu(pixels: &[u32], max_colors: usize) -> Vec<u32> {
    if max_colors == 0 || pixels.is_empty() {
        return Vec::new();
    }
    let mut moments = Moments {
        weights: vec![0; TOTAL_SIZE],
        red: vec![0; TOTAL_SIZE],
        green: vec![0; TOTAL_SIZE],
        blue: vec![0; TOTAL_SIZE],
        squares: vec![0.0; TOTAL_SIZE],
    };
    let shift = 8 - INDEX_BITS;
    for &pixel in pixels {
        let (r, g, b) = (red(pixel), green(pixel), blue(pixel));
        let moment_index = index(
            (r as usize >> shift) + 1,
            (g as usize >> shift) + 1,
            (b as usize >> shift) + 1,
        );
        moments.weights[moment_index] += 1;
        moments.red[moment_index] += r as i64;
        moments.green[moment_index] += g as i64;
        moments.blue[moment_index] += b as i64;
        moments.squares[moment_index] += (r * r + g * g + b * b) as f64;
    }
    for r in 1..INDEX_COUNT {
        let mut area = [0i64; INDEX_COUNT];
        let mut area_r = [0i64; INDEX_COUNT];
        let mut area_g = [0i64; INDEX_COUNT];
        let mut area_b = [0i64; INDEX_COUNT];
        let mut area_2 = [0f64; INDEX_COUNT];
        for g in 1..INDEX_COUNT {
            let (mut line, mut line_r, mut line_g, mut line_b, mut line_2) =
                (0i64, 0i64, 0i64, 0i64, 0f64);
            for b in 1..INDEX_COUNT {
                let moment_index = index(r, g, b);
                line += moments.weights[moment_index];
                line_r += moments.red[moment_index];
                line_g += moments.green[moment_index];
                line_b += moments.blue[moment_index];
                line_2 += moments.squares[moment_index];
                area[b] += line;
                area_r[b] += line_r;
                area_g[b] += line_g;
                area_b[b] += line_b;
                area_2[b] += line_2;
                let previous = index(r - 1, g, b);
                moments.weights[moment_index] = moments.weights[previous] + area[b];
                moments.red[moment_index] = moments.red[previous] + area_r[b];
                moments.green[moment_index] = moments.green[previous] + area_g[b];
                moments.blue[moment_index] = moments.blue[previous] + area_b[b];
                moments.squares[moment_index] = moments.squares[previous] + area_2[b];
            }
        }
    }

    let mut cubes = vec![Cube::default(); MAX_COLORS];
    cubes[0].r1 = INDEX_COUNT - 1;
    cubes[0].g1 = INDEX_COUNT - 1;
    cubes[0].b1 = INDEX_COUNT - 1;
    let mut volume_variance = vec![0.0; MAX_COLORS];
    let mut next = 0;
    let mut max_colors = max_colors;
    let mut i = 1;
    while i < max_colors {
        let (head, tail) = cubes.split_at_mut(i);
        if cut(&mut head[next], &mut tail[0], &moments) {
            volume_variance[next] = if head[next].vol > 1 {
                variance(&head[next], &moments)
            } else {
                0.0
            };
            volume_variance[i] = if tail[0].vol > 1 {
                variance(&tail[0], &moments)
            } else {
                0.0
            };
        } else {
            volume_variance[next] = 0.0;
            i -= 1;
        }
        next = 0;
        let mut temp = volume_variance[0];
        for (j, value) in volume_variance.iter().enumerate().take(i + 1).skip(1) {
            if *value > temp {
                temp = *value;
                next = j;
            }
        }
        if temp <= 0.0 {
            max_colors = i + 1;
            break;
        }
        i += 1;
    }

    let mut out = Vec::new();
    for cube in cubes.iter().take(max_colors) {
        let weight = volume(cube, &moments.weights);
        if weight > 0 {
            let r = (volume(cube, &moments.red) / weight) as i32;
            let g = (volume(cube, &moments.green) / weight) as i32;
            let b = (volume(cube, &moments.blue) / weight) as i32;
            out.push(argb_from_rgb(r, g, b));
        }
    }
    out
}

fn wsmeans(input: &[u32], starting: &[u32], max_colors: usize) -> Vec<(u32, u32)> {
    let mut slots: HashMap<u32, usize> = HashMap::new();
    let mut counts: Vec<u32> = Vec::new();
    let mut points: Vec<Lab> = Vec::new();
    for &pixel in input {
        match slots.get(&pixel) {
            Some(&slot) => counts[slot] += 1,
            None => {
                slots.insert(pixel, points.len());
                counts.push(1);
                points.push(lab_from_int(pixel));
            }
        }
    }
    let cluster_count = max_colors.min(points.len()).min(starting.len());
    if cluster_count == 0 {
        return Vec::new();
    }
    let mut clusters: Vec<Lab> = starting.iter().map(|&argb| lab_from_int(argb)).collect();
    let mut random = JavaRandom::new(SEED);
    let mut indices: Vec<usize> = points
        .iter()
        .map(|_| random.next_int(cluster_count as u32) as usize)
        .collect();
    let mut distances = vec![-1.0f64; cluster_count * cluster_count];
    let mut sums = vec![0.0f64; cluster_count];
    for iteration in 0..MAX_ITERATIONS {
        for i in 0..cluster_count {
            for j in i + 1..cluster_count {
                let distance = clusters[i].delta_e(&clusters[j]);
                distances[j * cluster_count + i] = distance;
                distances[i * cluster_count + j] = distance;
            }
            distances[i * cluster_count..(i + 1) * cluster_count].sort_by(f64::total_cmp);
        }
        let mut has_moved = false;
        for (i, point) in points.iter().enumerate() {
            let previous_index = indices[i];
            let previous_distance = point.delta_e(&clusters[previous_index]);
            let limit = 4.0 * previous_distance;
            let row = previous_index * cluster_count;
            let mut minimum = previous_distance;
            let mut new_index = None;
            for j in 0..cluster_count {
                if distances[row + j] >= limit {
                    break;
                }
                let distance = point.delta_e(&clusters[j]);
                if distance < minimum {
                    minimum = distance;
                    new_index = Some(j);
                }
            }
            if let Some(new_index) = new_index
                && (minimum.sqrt() - previous_distance.sqrt()).abs() > MIN_DELTA_E
            {
                has_moved = true;
                indices[i] = new_index;
            }
        }
        if !has_moved && iteration != 0 {
            break;
        }
        let mut l_sums = vec![0.0; cluster_count];
        let mut a_sums = vec![0.0; cluster_count];
        let mut b_sums = vec![0.0; cluster_count];
        sums.fill(0.0);
        for (i, point) in points.iter().enumerate() {
            let cluster = indices[i];
            let count = counts[i] as f64;
            sums[cluster] += count;
            l_sums[cluster] += point.l * count;
            a_sums[cluster] += point.a * count;
            b_sums[cluster] += point.b * count;
        }
        for i in 0..cluster_count {
            clusters[i] = if sums[i] == 0.0 {
                Lab::default()
            } else {
                Lab {
                    l: l_sums[i] / sums[i],
                    a: a_sums[i] / sums[i],
                    b: b_sums[i] / sums[i],
                }
            };
        }
    }
    let mut swatches: Vec<(u32, u32)> = Vec::new();
    for i in 0..cluster_count {
        if sums[i] == 0.0 {
            continue;
        }
        let argb = int_from_lab(clusters[i]);
        if swatches.iter().all(|&(known, _)| known != argb) {
            swatches.push((argb, sums[i] as u32));
        }
    }
    swatches
}

pub fn score(colors: &[(u32, u32)]) -> Vec<u32> {
    const TARGET_CHROMA: f64 = 48.0;
    const WEIGHT_PROPORTION: f64 = 0.7;
    const WEIGHT_CHROMA_ABOVE: f64 = 0.3;
    const WEIGHT_CHROMA_BELOW: f64 = 0.1;
    const CUTOFF_CHROMA: f64 = 5.0;
    const CUTOFF_EXCITED_PROPORTION: f64 = 0.01;
    const DESIRED: usize = 4;
    const FALLBACK: u32 = 0xFF4285F4;
    let sanitize = |degrees: i64| degrees.rem_euclid(360) as usize;
    let mut hcts = Vec::new();
    let mut hue_population = [0u64; 360];
    let mut population_sum = 0u64;
    for &(argb, population) in colors {
        let hct = Hct::new(Rgb::from_u32(argb));
        hue_population[hct.get_hue() as usize] += population as u64;
        population_sum += population as u64;
        hcts.push(hct);
    }
    let mut excited = [0.0f64; 360];
    for hue in 0..360i64 {
        let proportion = hue_population[hue as usize] as f64 / population_sum as f64;
        for neighbor in hue - 14..hue + 16 {
            excited[sanitize(neighbor)] += proportion;
        }
    }
    let mut scored: Vec<(Hct, f64)> = Vec::new();
    for hct in hcts {
        let proportion = excited[sanitize(hct.get_hue().round() as i64)];
        if hct.get_chroma() < CUTOFF_CHROMA || proportion <= CUTOFF_EXCITED_PROPORTION {
            continue;
        }
        let weight = if hct.get_chroma() < TARGET_CHROMA {
            WEIGHT_CHROMA_BELOW
        } else {
            WEIGHT_CHROMA_ABOVE
        };
        let score =
            proportion * 100.0 * WEIGHT_PROPORTION + (hct.get_chroma() - TARGET_CHROMA) * weight;
        scored.push((hct, score));
    }
    scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    let difference = |a: f64, b: f64| 180.0 - ((a - b).abs() - 180.0).abs();
    let mut chosen: Vec<Hct> = Vec::new();
    for degrees in (15..=90).rev() {
        chosen.clear();
        for (hct, _) in &scored {
            if !chosen
                .iter()
                .any(|other| difference(hct.get_hue(), other.get_hue()) < degrees as f64)
            {
                chosen.push(*hct);
            }
            if chosen.len() >= DESIRED {
                break;
            }
        }
        if chosen.len() >= DESIRED {
            break;
        }
    }
    if chosen.is_empty() {
        return vec![FALLBACK];
    }
    chosen
        .into_iter()
        .map(|hct| {
            let rgb: Rgb = hct.into();
            argb_from_rgb(rgb.red as i32, rgb.green as i32, rgb.blue as i32)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pattern_pixels() -> Vec<u32> {
        (0..4096u32)
            .map(|n| {
                let (x, y) = (n % 64, n / 64);
                let red = (x * 37 + y * 11) % 256;
                let green = (x * y) % 256;
                let blue = (x * 5 + y * 3 + x / 16 * 60) % 256;
                (red << 16) | (green << 8) | blue
            })
            .collect()
    }

    #[test]
    fn the_quantizer_matches_material_color_utilities() {
        let colors = celebi(&pattern_pixels(), 128);
        assert_eq!(colors.len(), 128);
        assert_eq!(
            colors[..6],
            [
                (0xff212028, 35),
                (0xff2ea71d, 42),
                (0xff931b2a, 58),
                (0xff97a72b, 39),
                (0xffae2095, 56),
                (0xff2f7fa1, 56),
            ]
        );
        assert_eq!(
            score(&colors),
            [0xff34ef26, 0xfff02022, 0xff6419e7, 0xff6ac1df]
        );
    }
}
