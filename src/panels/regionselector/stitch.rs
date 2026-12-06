use std::cmp::Reverse;
use std::collections::{HashMap, VecDeque};

pub const MAX_LINES: usize = 16_384;
pub const MAX_BYTES: usize = 128 * 1024 * 1024;
const CHANNELS: usize = 3;
const MAX_MISSES: u32 = 8;
const MIN_FRAME_SIDE: usize = 32;
const MIN_MATCHED_LINES: usize = 6;
const MIN_MATCH_PERCENT: usize = 60;
const MAX_REPEATS: usize = 4;
const MAX_SHIFT_CANDIDATES: usize = 8;
const MARGIN_PERCENT: usize = 8;
const MIN_NOISE_LINES: usize = 4;
const NOISE_DIVISOR: usize = 16;
const PREVIEW_SAMPLES: usize = 3;

pub struct Frame {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Start,
    Growth(usize),
    Revisit,
    Standstill,
    Mismatch,
    Limit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Vertical,
    Horizontal,
}

impl Axis {
    const BOTH: [Axis; 2] = [Axis::Vertical, Axis::Horizontal];

    fn index(self) -> usize {
        self as usize
    }

    fn extent(self, width: usize, height: usize) -> usize {
        match self {
            Axis::Vertical => height,
            Axis::Horizontal => width,
        }
    }

    fn cross_extent(self, width: usize, height: usize) -> usize {
        self.extent(height, width)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Start,
    End,
}

struct Lines {
    hashes: Vec<u64>,
    positions: HashMap<u64, Vec<usize>>,
}

impl Lines {
    fn new(hashes: Vec<u64>) -> Self {
        let mut positions: HashMap<u64, Vec<usize>> = HashMap::new();
        for (index, hash) in hashes.iter().enumerate() {
            positions.entry(*hash).or_default().push(index);
        }
        Lines { hashes, positions }
    }
}

struct Candidate {
    axis: Axis,
    hashes: Vec<u64>,
    changed: Vec<usize>,
}

pub struct Stitcher {
    max_lines: usize,
    max_bytes: usize,
    width: usize,
    height: usize,
    line_limit: usize,
    axis: Option<Axis>,
    first_frame: Option<Frame>,
    header: Vec<u8>,
    header_count: usize,
    content: VecDeque<Vec<u8>>,
    content_count: usize,
    origin: isize,
    anchor: isize,
    previous: [Option<Lines>; 2],
    grown_side: Side,
    has_moved: bool,
    miss_count: u32,
}

impl Stitcher {
    pub fn new() -> Self {
        Self::with_limits(MAX_LINES, MAX_BYTES)
    }

    pub fn with_limits(max_lines: usize, max_bytes: usize) -> Self {
        Stitcher {
            max_lines,
            max_bytes,
            width: 0,
            height: 0,
            line_limit: 0,
            axis: None,
            first_frame: None,
            header: Vec::new(),
            header_count: 0,
            content: VecDeque::new(),
            content_count: 0,
            origin: 0,
            anchor: 0,
            previous: [None, None],
            grown_side: Side::End,
            has_moved: false,
            miss_count: 0,
        }
    }

    pub fn axis(&self) -> Axis {
        self.axis.unwrap_or(Axis::Vertical)
    }

    pub fn size(&self) -> (usize, usize) {
        let count = self.line_count();
        match self.axis() {
            Axis::Vertical => (self.width, count),
            Axis::Horizontal => (count, self.height),
        }
    }

    pub fn has_moved(&self) -> bool {
        self.has_moved
    }

    pub fn has_lost_track(&self) -> bool {
        self.miss_count >= MAX_MISSES
    }

    pub fn is_full(&self) -> bool {
        self.width > 0 && self.line_count() >= self.line_limit
    }

    fn line_bytes(&self) -> usize {
        self.axis().cross_extent(self.width, self.height) * CHANNELS
    }

    fn line_count(&self) -> usize {
        match &self.first_frame {
            Some(frame) => frame.pixels.len() / (frame.width * CHANNELS),
            None => {
                self.header
                    .len()
                    .checked_div(self.line_bytes())
                    .unwrap_or(0)
                    + self.content_count
            }
        }
    }

    pub fn reject(&mut self) -> Outcome {
        self.miss_count += 1;
        Outcome::Mismatch
    }

    pub fn push(&mut self, frame: Frame) -> Outcome {
        if self.is_full() {
            return Outcome::Limit;
        }
        if frame.width < MIN_FRAME_SIDE
            || frame.height < MIN_FRAME_SIDE
            || frame.pixels.len() != frame.width * frame.height * CHANNELS
        {
            return self.reject();
        }
        if self.width == 0 {
            return self.start(frame);
        }
        if frame.width != self.width || frame.height != self.height {
            return self.reject();
        }
        let mut candidates: Vec<Candidate> = self
            .axis
            .map_or(Axis::BOTH.to_vec(), |axis| vec![axis])
            .into_iter()
            .filter_map(|axis| {
                let previous = self.previous[axis.index()].as_ref()?;
                let hashes = hash_lines(&frame, axis);
                let changed = (0..hashes.len())
                    .filter(|&index| hashes[index] != previous.hashes[index])
                    .collect();
                Some(Candidate {
                    axis,
                    hashes,
                    changed,
                })
            })
            .collect();
        if candidates
            .iter()
            .all(|candidate| candidate.changed.is_empty())
        {
            self.miss_count = 0;
            return Outcome::Standstill;
        }
        let best = candidates
            .iter()
            .enumerate()
            .filter_map(|(index, candidate)| {
                let previous = self.previous[candidate.axis.index()].as_ref()?;
                let (shift, matched_count) =
                    find_shift(&candidate.hashes, &candidate.changed, previous)?;
                Some((matched_count, Reverse(candidate.axis.index()), index, shift))
            })
            .max();
        let Some((_, _, index, shift)) = best else {
            let is_noise = candidates.iter().any(|candidate| {
                let extent = candidate.hashes.len();
                candidate.changed.len() <= MIN_NOISE_LINES.max(extent / NOISE_DIVISOR)
            });
            if is_noise {
                self.miss_count = 0;
                return Outcome::Standstill;
            }
            if !self.has_moved {
                return self.start(frame);
            }
            return self.reject();
        };
        let candidate = candidates.swap_remove(index);
        self.place(&frame, candidate, shift)
    }

    fn start(&mut self, mut frame: Frame) -> Outcome {
        self.width = frame.width;
        self.height = frame.height;
        self.line_limit = self.limit_for(Axis::Vertical);
        self.axis = None;
        self.header.clear();
        self.header_count = 0;
        self.content.clear();
        self.content_count = 0;
        self.has_moved = false;
        self.previous = Axis::BOTH.map(|axis| Some(Lines::new(hash_lines(&frame, axis))));
        let count = frame.height.min(self.line_limit);
        frame.pixels.truncate(count * frame.width * CHANNELS);
        frame.height = count;
        self.first_frame = Some(frame);
        self.miss_count = 0;
        if self.is_full() {
            Outcome::Limit
        } else {
            Outcome::Start
        }
    }

    fn limit_for(&self, axis: Axis) -> usize {
        let line_bytes = axis.cross_extent(self.width, self.height) * CHANNELS;
        self.max_lines.min(self.max_bytes / line_bytes).max(1)
    }

    fn lock(&mut self, axis: Axis, header_count: usize, content_end: usize) {
        let Some(first_frame) = self.first_frame.take() else {
            return;
        };
        self.axis = Some(axis);
        self.line_limit = self.limit_for(axis);
        self.previous[1 - axis.index()] = None;
        self.header = take_lines(&first_frame, axis, 0, header_count);
        self.header_count = header_count;
        self.content
            .push_back(take_lines(&first_frame, axis, header_count, content_end));
        self.content_count = content_end - header_count;
        self.origin = header_count as isize;
        self.anchor = 0;
        self.has_moved = true;
    }

    fn place(&mut self, frame: &Frame, candidate: Candidate, shift: isize) -> Outcome {
        let axis = candidate.axis;
        let Some(previous) = &self.previous[axis.index()] else {
            return self.reject();
        };
        let leading_count = candidate
            .hashes
            .iter()
            .zip(&previous.hashes)
            .take_while(|(hash, previous_hash)| hash == previous_hash)
            .count();
        let footer_count = candidate
            .hashes
            .iter()
            .zip(&previous.hashes)
            .rev()
            .take_while(|(hash, previous_hash)| hash == previous_hash)
            .count();
        let content_end = candidate.hashes.len() - footer_count;
        if !self.has_moved {
            self.lock(axis, leading_count, content_end);
        }
        let header_count = self.header_count;
        let new_top = self.anchor + shift;
        let end = self.origin + self.content_count as isize;
        let lower = header_count.min(content_end);
        let clamp = |position: isize| position.clamp(lower as isize, content_end as isize) as usize;
        let append_from = clamp(end - new_top);
        let prepend_to = clamp(self.origin - new_top);
        let room = self.line_limit.saturating_sub(self.line_count());
        let append_count = (content_end - append_from).min(room);
        let prepend_count = (prepend_to - lower).min(room - append_count);
        if append_count > 0 {
            self.content.push_back(take_lines(
                frame,
                axis,
                append_from,
                append_from + append_count,
            ));
            self.content_count += append_count;
            self.grown_side = Side::End;
        }
        if prepend_count > 0 {
            self.content.push_front(take_lines(
                frame,
                axis,
                prepend_to - prepend_count,
                prepend_to,
            ));
            self.content_count += prepend_count;
            self.origin -= prepend_count as isize;
            self.grown_side = Side::Start;
        }
        self.anchor = new_top;
        self.previous[axis.index()] = Some(Lines::new(candidate.hashes));
        self.miss_count = 0;
        match (self.is_full(), append_count + prepend_count) {
            (true, _) => Outcome::Limit,
            (false, 0) => Outcome::Revisit,
            (false, count) => Outcome::Growth(count),
        }
    }

    fn collect_lines(&self) -> Vec<&[u8]> {
        if self.width == 0 {
            return Vec::new();
        }
        if let Some(frame) = &self.first_frame {
            return frame.pixels.chunks_exact(frame.width * CHANNELS).collect();
        }
        let line_bytes = self.line_bytes();
        self.header
            .chunks_exact(line_bytes)
            .chain(
                self.content
                    .iter()
                    .flat_map(|piece| piece.chunks_exact(line_bytes)),
            )
            .collect()
    }

    pub fn build_preview(&self, max_width: usize, max_height: usize) -> Option<Frame> {
        let lines = self.collect_lines();
        if lines.is_empty() || max_width == 0 || max_height == 0 {
            return None;
        }
        let axis = self.axis();
        let (along_max, cross_max) = match axis {
            Axis::Vertical => (max_height, max_width),
            Axis::Horizontal => (max_width, max_height),
        };
        let cross = lines[0].len() / CHANNELS;
        let out_cross = cross.min(cross_max);
        let scale = out_cross as f64 / cross as f64;
        let shown = lines.len().min((along_max as f64 / scale) as usize).max(1);
        let out_along = ((shown as f64 * scale).round() as usize).max(1);
        let first = match self.grown_side {
            Side::Start => 0,
            Side::End => lines.len() - shown,
        };
        let (out_width, out_height) = match axis {
            Axis::Vertical => (out_cross, out_along),
            Axis::Horizontal => (out_along, out_cross),
        };
        let mut pixels = vec![0u8; out_width * out_height * CHANNELS];
        for along in 0..out_along {
            let top = first + along * shown / out_along;
            let bottom = (first + (along + 1) * shown / out_along).max(top + 1);
            for across in 0..out_cross {
                let left = across * cross / out_cross;
                let right = ((across + 1) * cross / out_cross).max(left + 1);
                let (x, y) = match axis {
                    Axis::Vertical => (across, along),
                    Axis::Horizontal => (along, across),
                };
                for channel in 0..CHANNELS {
                    let mut sum = 0usize;
                    for sample_along in 0..PREVIEW_SAMPLES {
                        let line = lines[top + (bottom - top) * sample_along / PREVIEW_SAMPLES];
                        for sample_across in 0..PREVIEW_SAMPLES {
                            let position = left + (right - left) * sample_across / PREVIEW_SAMPLES;
                            sum += line[position * CHANNELS + channel] as usize;
                        }
                    }
                    pixels[(y * out_width + x) * CHANNELS + channel] =
                        (sum / (PREVIEW_SAMPLES * PREVIEW_SAMPLES)) as u8;
                }
            }
        }
        Some(Frame {
            width: out_width,
            height: out_height,
            pixels,
        })
    }

    pub fn into_frame(self) -> Option<Frame> {
        if let Some(frame) = self.first_frame {
            return (frame.height > 0).then_some(frame);
        }
        let count = self.line_count();
        let line_bytes = self.line_bytes();
        if count == 0 {
            return None;
        }
        let (axis, width, height) = (self.axis(), self.width, self.height);
        let mut lines = self.header;
        for piece in self.content {
            lines.extend_from_slice(&piece);
        }
        Some(match axis {
            Axis::Vertical => Frame {
                width,
                height: count,
                pixels: lines,
            },
            Axis::Horizontal => {
                let mut pixels = Vec::with_capacity(lines.len());
                for y in 0..height {
                    for x in 0..count {
                        let start = x * line_bytes + y * CHANNELS;
                        pixels.extend_from_slice(&lines[start..start + CHANNELS]);
                    }
                }
                Frame {
                    width: count,
                    height,
                    pixels,
                }
            }
        })
    }
}

fn take_lines(frame: &Frame, axis: Axis, first: usize, last: usize) -> Vec<u8> {
    match axis {
        Axis::Vertical => {
            let row_bytes = frame.width * CHANNELS;
            frame.pixels[first * row_bytes..last * row_bytes].to_vec()
        }
        Axis::Horizontal => {
            let mut lines = Vec::with_capacity((last - first) * frame.height * CHANNELS);
            for x in first..last {
                for y in 0..frame.height {
                    let start = (y * frame.width + x) * CHANNELS;
                    lines.extend_from_slice(&frame.pixels[start..start + CHANNELS]);
                }
            }
            lines
        }
    }
}

fn hash_lines(frame: &Frame, axis: Axis) -> Vec<u64> {
    match axis {
        Axis::Vertical => hash_rows(frame),
        Axis::Horizontal => hash_columns(frame),
    }
}

fn hash_rows(frame: &Frame) -> Vec<u64> {
    let margin = frame.width * MARGIN_PERCENT / 100;
    let end_byte = (frame.width - margin) * CHANNELS;
    let row_bytes = frame.width * CHANNELS;
    frame
        .pixels
        .chunks_exact(row_bytes)
        .map(|row| hash_line(&row[..end_byte]))
        .collect()
}

fn hash_columns(frame: &Frame) -> Vec<u64> {
    let margin = frame.height * MARGIN_PERCENT / 100;
    let mut column = Vec::with_capacity((frame.height - margin) * CHANNELS);
    (0..frame.width)
        .map(|x| {
            column.clear();
            for y in 0..frame.height - margin {
                let start = (y * frame.width + x) * CHANNELS;
                column.extend_from_slice(&frame.pixels[start..start + CHANNELS]);
            }
            hash_line(&column)
        })
        .collect()
}

fn hash_line(line: &[u8]) -> u64 {
    const MULTIPLIER: u64 = 0x517c_c1b7_2722_0a95;
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let (words, remainder) = line.as_chunks::<8>();
    for word in words {
        let value = u64::from_le_bytes(*word);
        hash = (hash.rotate_left(5) ^ value).wrapping_mul(MULTIPLIER);
    }
    for byte in remainder {
        hash = (hash.rotate_left(5) ^ u64::from(*byte)).wrapping_mul(MULTIPLIER);
    }
    hash
}

fn find_shift(hashes: &[u64], changed_lines: &[usize], previous: &Lines) -> Option<(isize, usize)> {
    let mut votes: HashMap<isize, usize> = HashMap::new();
    for &index in changed_lines {
        let Some(positions) = previous.positions.get(&hashes[index]) else {
            continue;
        };
        if positions.len() > MAX_REPEATS {
            continue;
        }
        for &position in positions {
            *votes.entry(position as isize - index as isize).or_default() += 1;
        }
    }
    let mut shift_votes: Vec<(isize, usize)> = votes.into_iter().collect();
    shift_votes
        .sort_by_key(|&(shift, count)| Reverse((count, Reverse(shift.unsigned_abs()), shift)));
    shift_votes
        .into_iter()
        .take(MAX_SHIFT_CANDIDATES)
        .filter_map(|(shift, _)| {
            let (mut matched_count, mut compared_count) = (0, 0);
            for &index in changed_lines {
                let Some(&previous_hash) = usize::try_from(index as isize + shift)
                    .ok()
                    .and_then(|position| previous.hashes.get(position))
                else {
                    continue;
                };
                compared_count += 1;
                matched_count += usize::from(previous_hash == hashes[index]);
            }
            (matched_count >= MIN_MATCHED_LINES
                && matched_count * 100 >= compared_count * MIN_MATCH_PERCENT)
                .then(|| (matched_count * 100 / compared_count, matched_count, shift))
        })
        .max_by_key(|&(percent, matched_count, shift)| {
            (percent, matched_count, Reverse(shift.unsigned_abs()))
        })
        .map(|(_, matched_count, shift)| (shift, matched_count))
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDTH: usize = 40;
    const FRAME_HEIGHT: usize = 100;

    fn generate_row(seed: u64) -> Vec<u8> {
        let mut state = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (0..WIDTH * CHANNELS)
            .map(|_| {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                (state >> 56) as u8
            })
            .collect()
    }

    fn generate_rows(seed: u64, count: usize) -> Vec<Vec<u8>> {
        (0..count as u64)
            .map(|index| generate_row(seed + index))
            .collect()
    }

    fn build_frame(rows: &[Vec<u8>]) -> Frame {
        Frame {
            width: WIDTH,
            height: rows.len(),
            pixels: rows.concat(),
        }
    }

    fn capture(page: &[Vec<u8>], offset: usize) -> Frame {
        build_frame(&page[offset..offset + FRAME_HEIGHT])
    }

    fn read_canvas(stitcher: Stitcher) -> Vec<Vec<u8>> {
        let frame = stitcher.into_frame().unwrap();
        frame
            .pixels
            .chunks(WIDTH * CHANNELS)
            .map(<[u8]>::to_vec)
            .collect()
    }

    const WIDE_WIDTH: usize = 100;
    const PAGE_COLUMNS: usize = 4;

    fn build_column_frame(columns: &[Vec<u8>]) -> Frame {
        let pixels = (0..WIDTH)
            .flat_map(|y| {
                columns
                    .iter()
                    .flat_map(move |column| column[y * CHANNELS..(y + 1) * CHANNELS].to_vec())
            })
            .collect();
        Frame {
            width: columns.len(),
            height: WIDTH,
            pixels,
        }
    }

    fn capture_columns(page: &[Vec<u8>], offset: usize) -> Frame {
        build_column_frame(&page[offset..offset + WIDE_WIDTH])
    }

    fn read_columns(stitcher: Stitcher) -> Vec<Vec<u8>> {
        let frame = stitcher.into_frame().unwrap();
        (0..frame.width)
            .map(|x| {
                (0..frame.height)
                    .flat_map(|y| {
                        frame.pixels[(y * frame.width + x) * CHANNELS..][..CHANNELS].to_vec()
                    })
                    .collect()
            })
            .collect()
    }

    fn generate_grid(count: usize) -> Vec<Vec<u8>> {
        (0..count as u64)
            .map(|row| {
                (0..PAGE_COLUMNS as u64)
                    .flat_map(|part| generate_row(row * 10 + part * 1_000_000 + 1))
                    .collect()
            })
            .collect()
    }

    fn crop(grid: &[Vec<u8>], x: usize, y: usize, width: usize, height: usize) -> Frame {
        let pixels = grid[y..y + height]
            .iter()
            .flat_map(|row| row[x * CHANNELS..(x + width) * CHANNELS].to_vec())
            .collect();
        Frame {
            width,
            height,
            pixels,
        }
    }

    fn push_all(
        stitcher: &mut Stitcher,
        offsets: &[usize],
        capture: impl Fn(usize) -> Frame,
    ) -> Vec<Outcome> {
        offsets
            .iter()
            .map(|&offset| stitcher.push(capture(offset)))
            .collect()
    }

    #[test]
    fn scrolling_down_rebuilds_the_page_from_overlapping_frames() {
        let mut page = generate_rows(1, 300);
        for blank in &mut page[120..160] {
            *blank = vec![255; WIDTH * CHANNELS];
        }
        let mut stitcher = Stitcher::new();
        let outcomes: Vec<Outcome> = [0, 30, 70, 150, 200]
            .into_iter()
            .map(|offset| stitcher.push(capture(&page, offset)))
            .collect();
        assert_eq!(
            outcomes,
            [
                Outcome::Start,
                Outcome::Growth(30),
                Outcome::Growth(40),
                Outcome::Growth(80),
                Outcome::Growth(50),
            ]
        );
        assert!(read_canvas(stitcher) == page);
    }

    #[test]
    fn lines_that_differ_only_at_their_start_are_matched() {
        let page: Vec<Vec<u8>> = generate_rows(1, 300)
            .into_iter()
            .map(|mut line| {
                line[2 * CHANNELS..].fill(0);
                line
            })
            .collect();
        let mut vertical_stitcher = Stitcher::new();
        let outcomes = push_all(&mut vertical_stitcher, &[0, 30, 60], |offset| {
            capture(&page, offset)
        });
        assert_eq!(
            outcomes,
            [Outcome::Start, Outcome::Growth(30), Outcome::Growth(30)]
        );
        assert!(read_canvas(vertical_stitcher) == page[..160]);

        let mut horizontal_stitcher = Stitcher::new();
        let outcomes = push_all(&mut horizontal_stitcher, &[0, 30, 60], |offset| {
            capture_columns(&page, offset)
        });
        assert_eq!(
            outcomes,
            [Outcome::Start, Outcome::Growth(30), Outcome::Growth(30)]
        );
        assert!(read_columns(horizontal_stitcher) == page[..160]);
    }

    #[test]
    fn a_header_and_a_footer_that_stay_in_place_are_not_repeated() {
        let page = generate_rows(1, 300);
        let header = generate_rows(5000, 8);
        let footer = generate_rows(6000, 8);
        let build_barred_frame = |offset: usize| {
            build_frame(&[&header[..], &page[offset..offset + 84], &footer[..]].concat())
        };
        let mut stitcher = Stitcher::new();
        for offset in [0, 30, 60, 100] {
            assert_ne!(
                stitcher.push(build_barred_frame(offset)),
                Outcome::Mismatch,
                "{offset}"
            );
        }
        let expected_rows = [&header[..], &page[..184]].concat();
        assert!(read_canvas(stitcher) == expected_rows);
    }

    #[test]
    fn a_frame_without_movement_adds_nothing() {
        let page = generate_rows(1, 200);
        let mut stitcher = Stitcher::new();
        stitcher.push(capture(&page, 0));
        assert_eq!(stitcher.push(capture(&page, 0)), Outcome::Standstill);
        let mut blinking_rows = page[..FRAME_HEIGHT].to_vec();
        blinking_rows[40] = generate_row(9000);
        blinking_rows[41] = generate_row(9001);
        assert_eq!(
            stitcher.push(build_frame(&blinking_rows)),
            Outcome::Standstill
        );
        assert_eq!(stitcher.size().1, FRAME_HEIGHT);
        assert!(!stitcher.has_moved());
    }

    #[test]
    fn a_frame_that_matches_nothing_is_rejected_and_the_next_match_carries_on() {
        let page = generate_rows(1, 200);
        let other = generate_rows(70_000, 200);
        let mut stitcher = Stitcher::new();
        stitcher.push(capture(&page, 0));
        stitcher.push(capture(&page, 20));
        assert_eq!(stitcher.push(capture(&other, 0)), Outcome::Mismatch);
        assert_eq!(stitcher.size().1, 120);
        assert_eq!(stitcher.push(capture(&page, 40)), Outcome::Growth(20));
        assert_eq!(stitcher.size().1, 140);
    }

    #[test]
    fn a_frame_that_matches_nothing_before_any_growth_becomes_the_new_start() {
        let page = generate_rows(1, 200);
        let other = generate_rows(70_000, 200);
        let mut stitcher = Stitcher::new();
        stitcher.push(capture(&page, 0));
        for seed in 0..MAX_MISSES as u64 * 2 {
            let unrelated = generate_rows(80_000 + seed * 1_000, FRAME_HEIGHT);
            assert_eq!(stitcher.push(build_frame(&unrelated)), Outcome::Start);
        }
        assert!(!stitcher.has_lost_track());
        stitcher.push(capture(&other, 0));
        assert_eq!(stitcher.push(capture(&other, 40)), Outcome::Growth(40));
        assert!(read_canvas(stitcher) == other[..140]);
    }

    #[test]
    fn the_stitcher_gives_up_after_consecutive_misses_and_a_match_resets_the_count() {
        let page = generate_rows(1, 200);
        let other = generate_rows(70_000, 200);
        let mut stitcher = Stitcher::new();
        stitcher.push(capture(&page, 0));
        stitcher.push(capture(&page, 10));
        for _ in 0..MAX_MISSES - 1 {
            stitcher.push(capture(&other, 0));
        }
        assert!(!stitcher.has_lost_track());
        stitcher.push(capture(&page, 20));
        for _ in 0..MAX_MISSES - 1 {
            stitcher.push(capture(&other, 0));
        }
        assert!(!stitcher.has_lost_track());
        stitcher.push(capture(&other, 0));
        assert!(stitcher.has_lost_track());
    }

    #[test]
    fn scrolling_back_does_not_repeat_rows() {
        let page = generate_rows(1, 300);
        let mut stitcher = Stitcher::new();
        let outcomes: Vec<Outcome> = [0, 60, 20, 100]
            .into_iter()
            .map(|offset| stitcher.push(capture(&page, offset)))
            .collect();
        assert_eq!(
            outcomes,
            [
                Outcome::Start,
                Outcome::Growth(60),
                Outcome::Revisit,
                Outcome::Growth(40),
            ]
        );
        assert!(read_canvas(stitcher) == page[..200]);
    }

    #[test]
    fn the_stitched_height_stops_at_the_row_cap_and_at_the_byte_cap() {
        let page = generate_rows(1, 300);
        let row_bytes = WIDTH * CHANNELS;
        for mut stitcher in [
            Stitcher::with_limits(150, usize::MAX),
            Stitcher::with_limits(usize::MAX, 150 * row_bytes),
        ] {
            assert_eq!(stitcher.push(capture(&page, 0)), Outcome::Start);
            assert_eq!(stitcher.push(capture(&page, 60)), Outcome::Limit);
            assert_eq!(stitcher.size().1, 150);
            assert!(stitcher.is_full());
            assert_eq!(stitcher.push(capture(&page, 100)), Outcome::Limit);
            assert!(read_canvas(stitcher) == page[..150]);
        }
    }

    #[test]
    fn a_frame_of_another_size_is_rejected() {
        let page = generate_rows(1, 200);
        let mut stitcher = Stitcher::new();
        stitcher.push(capture(&page, 0));
        assert_eq!(stitcher.push(build_frame(&page[..60])), Outcome::Mismatch);
        assert_eq!(stitcher.push(build_frame(&page[..10])), Outcome::Mismatch);
        assert_eq!(stitcher.size().1, FRAME_HEIGHT);
    }

    #[test]
    fn the_preview_shows_the_last_rows_and_never_enlarges() {
        let rows: Vec<Vec<u8>> = (0..FRAME_HEIGHT)
            .map(|index| vec![index as u8 * 2; WIDTH * CHANNELS])
            .collect();
        let mut stitcher = Stitcher::new();
        assert!(stitcher.build_preview(20, 10).is_none());
        stitcher.push(build_frame(&rows));
        let full_preview = stitcher.build_preview(1000, 1000).unwrap();
        assert_eq!(
            (full_preview.width, full_preview.height),
            (WIDTH, FRAME_HEIGHT)
        );
        let small_preview = stitcher.build_preview(20, 10).unwrap();
        assert_eq!((small_preview.width, small_preview.height), (20, 10));
        assert!(
            small_preview.pixels[0] >= 160,
            "{}",
            small_preview.pixels[0]
        );
        let bottom_value = small_preview.pixels[(9 * 20) * CHANNELS];
        assert!((190..=198).contains(&bottom_value), "{bottom_value}");
    }

    #[test]
    fn scrolling_up_prepends_the_rows_above_the_start() {
        let page = generate_rows(1, 300);
        let mut stitcher = Stitcher::new();
        let outcomes = push_all(&mut stitcher, &[150, 120, 80], |offset| {
            capture(&page, offset)
        });
        assert_eq!(
            outcomes,
            [Outcome::Start, Outcome::Growth(30), Outcome::Growth(40)]
        );
        assert_eq!(stitcher.size(), (WIDTH, 170));
        assert!(read_canvas(stitcher) == page[80..250]);
    }

    #[test]
    fn scrolling_back_and_forth_on_one_axis_adds_each_row_once() {
        let page = generate_rows(1, 300);
        let mut stitcher = Stitcher::new();
        let outcomes = push_all(&mut stitcher, &[100, 130, 90, 140, 60, 100], |offset| {
            capture(&page, offset)
        });
        assert_eq!(
            outcomes,
            [
                Outcome::Start,
                Outcome::Growth(30),
                Outcome::Growth(10),
                Outcome::Growth(10),
                Outcome::Growth(30),
                Outcome::Revisit,
            ]
        );
        assert!(read_canvas(stitcher) == page[60..240]);
    }

    #[test]
    fn a_header_stays_on_top_when_scrolling_up() {
        let page = generate_rows(1, 300);
        let header = generate_rows(5000, 8);
        let build_headed_frame =
            |offset: usize| build_frame(&[&header[..], &page[offset..offset + 92]].concat());
        let mut stitcher = Stitcher::new();
        for offset in [100, 70, 40] {
            assert_ne!(stitcher.push(build_headed_frame(offset)), Outcome::Mismatch);
        }
        assert!(read_canvas(stitcher) == [&header[..], &page[40..192]].concat());
    }

    #[test]
    fn identical_rows_at_the_top_of_later_frames_are_not_taken_for_a_header() {
        let mut page = generate_rows(1, 300);
        for blank in &mut page[150..190] {
            *blank = vec![255; WIDTH * CHANNELS];
        }
        let mut stitcher = Stitcher::new();
        let outcomes = push_all(&mut stitcher, &[160, 195, 165, 155], |offset| {
            capture(&page, offset)
        });
        assert_eq!(
            outcomes,
            [
                Outcome::Start,
                Outcome::Growth(35),
                Outcome::Revisit,
                Outcome::Growth(5),
            ]
        );
        assert!(read_canvas(stitcher) == page[155..295]);
    }

    #[test]
    fn scrolling_right_and_left_builds_a_wide_image() {
        let page = generate_rows(1, 300);
        let mut stitcher = Stitcher::new();
        let outcomes = push_all(&mut stitcher, &[100, 130, 70, 150, 110], |offset| {
            capture_columns(&page, offset)
        });
        assert_eq!(
            outcomes,
            [
                Outcome::Start,
                Outcome::Growth(30),
                Outcome::Growth(30),
                Outcome::Growth(20),
                Outcome::Revisit,
            ]
        );
        assert_eq!(stitcher.axis(), Axis::Horizontal);
        assert_eq!(stitcher.size(), (180, WIDTH));
        assert!(read_columns(stitcher) == page[70..250]);
    }

    #[test]
    fn a_repeating_table_scrolls_by_the_shift_that_matches_every_line() {
        let page: Vec<Vec<u8>> = (0..300u64)
            .map(|x| {
                let (cell, offset) = (x / 4, x % 4);
                let label = match offset {
                    2 => cell / 10,
                    3 => cell % 10,
                    _ => 0,
                };
                generate_row(1 + offset * 1_000 + label)
            })
            .collect();
        let mut stitcher = Stitcher::new();
        let outcomes = push_all(&mut stitcher, &[0, 60], |offset| {
            capture_columns(&page, offset)
        });
        assert_eq!(outcomes, [Outcome::Start, Outcome::Growth(60)]);
        assert!(read_columns(stitcher) == page[..160]);
    }

    #[test]
    fn a_left_strip_stays_in_place_and_a_right_strip_is_left_out() {
        let page = generate_rows(1, 300);
        let left_strip = generate_rows(5000, 8);
        let right_strip = generate_rows(6000, 8);
        let build_stripped_frame = |offset: usize| {
            build_column_frame(
                &[
                    &left_strip[..],
                    &page[offset..offset + 84],
                    &right_strip[..],
                ]
                .concat(),
            )
        };
        let mut stitcher = Stitcher::new();
        for offset in [0, 30, 60, 100] {
            assert_ne!(
                stitcher.push(build_stripped_frame(offset)),
                Outcome::Mismatch
            );
        }
        assert!(read_columns(stitcher) == [&left_strip[..], &page[..184]].concat());
    }

    #[test]
    fn the_first_movement_locks_the_axis_and_the_other_axis_matches_nothing() {
        let grid = generate_grid(300);
        let mut vertical = Stitcher::new();
        vertical.push(crop(&grid, 0, 0, 40, 100));
        assert_eq!(
            vertical.push(crop(&grid, 0, 30, 40, 100)),
            Outcome::Growth(30)
        );
        assert_eq!(
            vertical.push(crop(&grid, 10, 30, 40, 100)),
            Outcome::Mismatch
        );
        assert_eq!(vertical.size(), (40, 130));
        assert_eq!(
            vertical.push(crop(&grid, 0, 60, 40, 100)),
            Outcome::Growth(30)
        );

        let mut horizontal = Stitcher::new();
        horizontal.push(crop(&grid, 0, 0, 100, 40));
        assert_eq!(
            horizontal.push(crop(&grid, 30, 0, 100, 40)),
            Outcome::Growth(30)
        );
        assert_eq!(
            horizontal.push(crop(&grid, 30, 10, 100, 40)),
            Outcome::Mismatch
        );
        assert_eq!(horizontal.size(), (130, 40));
        assert_eq!(
            horizontal.push(crop(&grid, 60, 0, 100, 40)),
            Outcome::Growth(30)
        );
        assert!(!horizontal.has_lost_track());
    }

    #[test]
    fn the_wide_image_stops_at_the_column_cap() {
        let page = generate_rows(1, 300);
        let mut stitcher = Stitcher::with_limits(150, usize::MAX);
        assert_eq!(stitcher.push(capture_columns(&page, 0)), Outcome::Start);
        assert_eq!(stitcher.push(capture_columns(&page, 60)), Outcome::Limit);
        assert_eq!(stitcher.size(), (150, WIDTH));
        assert!(read_columns(stitcher) == page[..150]);
    }

    #[test]
    fn the_preview_shows_the_end_that_grew_and_fits_a_wide_image_in_its_box() {
        let rows: Vec<Vec<u8>> = (0..240)
            .map(|index| vec![index as u8; WIDTH * CHANNELS])
            .collect();
        let mut stitcher = Stitcher::new();
        stitcher.push(capture(&rows, 100));
        stitcher.push(capture(&rows, 60));
        let top = stitcher.build_preview(1000, 20).unwrap();
        assert!((60..=80).contains(&top.pixels[0]), "{}", top.pixels[0]);
        stitcher.push(capture(&rows, 130));
        let bottom = stitcher.build_preview(1000, 20).unwrap();
        let last = bottom.pixels[(bottom.height - 1) * bottom.width * CHANNELS];
        assert!(last >= 210, "{last}");

        let columns: Vec<Vec<u8>> = (0..300)
            .map(|index| vec![index as u8; WIDTH * CHANNELS])
            .collect();
        let mut wide = Stitcher::new();
        wide.push(capture_columns(&columns, 0));
        wide.push(capture_columns(&columns, 40));
        let preview = wide.build_preview(50, 20).unwrap();
        assert_eq!((preview.width, preview.height), (50, 20));
    }
}
