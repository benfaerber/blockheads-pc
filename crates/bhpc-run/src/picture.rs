//! A picture drawn as rows of colour letters: what the agent hands an easel instead of a photo.

use crate::png;

/// The letters a picture is drawn with, each with its name and its red, green and blue.
const PALETTE: [(char, &str, [u8; 3]); 26] = [
    ('w', "white", [255, 255, 255]),
    ('k', "black", [0, 0, 0]),
    ('1', "light grey", [200, 200, 200]),
    ('2', "grey", [128, 128, 128]),
    ('3', "dark grey", [64, 64, 64]),
    ('r', "red", [220, 40, 40]),
    ('R', "dark red", [130, 20, 20]),
    ('o', "orange", [240, 140, 30]),
    ('y', "yellow", [250, 225, 50]),
    ('Y', "gold", [200, 160, 30]),
    ('g', "green", [60, 170, 60]),
    ('G', "dark green", [25, 95, 35]),
    ('l', "lime", [160, 220, 60]),
    ('c', "cyan", [60, 210, 220]),
    ('t', "teal", [20, 130, 130]),
    ('b', "blue", [50, 90, 220]),
    ('B', "dark blue", [20, 35, 120]),
    ('s', "sky blue", [140, 200, 250]),
    ('p', "purple", [140, 70, 200]),
    ('P', "dark purple", [75, 30, 110]),
    ('m', "magenta", [220, 60, 190]),
    ('i', "pink", [250, 170, 200]),
    ('n', "brown", [140, 90, 45]),
    ('N', "dark brown", [80, 50, 25]),
    ('a', "sand", [230, 210, 150]),
    ('f', "skin", [240, 190, 150]),
];

/// A picture as its painter drew it: one colour a letter, top row first.
#[derive(Debug, PartialEq)]
pub struct Picture {
    width: u32,
    height: u32,
    colours: Vec<[u8; 3]>,
}

impl Picture {
    /// The most letters in a row and the most rows: the pixels of the game's largest painting.
    pub const MOST: usize = 96;

    /// The palette in words, for whoever draws.
    pub fn palette() -> String {
        PALETTE.iter().map(|(letter, name, _)| format!("{letter} {name}")).collect::<Vec<_>>().join(", ")
    }

    fn colour(letter: char) -> Option<[u8; 3]> {
        PALETTE.iter().find(|(known, _, _)| *known == letter).map(|(_, _, colour)| *colour)
    }

    /// Reads the rows of a picture; a word may hold several rows with `/` between them.
    pub fn drawn(words: &[String]) -> Result<Picture, String> {
        let rows: Vec<&str> = words.iter().flat_map(|word| word.split('/')).filter(|row| !row.is_empty()).collect();
        let width = rows.first().map_or(0, |row| row.chars().count());
        if width == 0 {
            return Err("the picture has no rows".to_string());
        }
        if width > Self::MOST || rows.len() > Self::MOST {
            let (most, tall) = (Self::MOST, rows.len());
            return Err(format!("the picture is {width} wide and {tall} high: {most} by {most} is the most"));
        }
        let mut colours = Vec::with_capacity(width * rows.len());
        for (number, row) in rows.iter().enumerate() {
            let letters = row.chars().count();
            if letters != width {
                return Err(format!("row {} has {letters} letters and the first row {width}", number + 1));
            }
            for letter in row.chars() {
                let unknown =
                    || format!("'{letter}' in row {} is no colour; the colours: {}", number + 1, Self::palette());
                colours.push(Self::colour(letter).ok_or_else(unknown)?);
            }
        }
        Ok(Picture { width: width as u32, height: rows.len() as u32, colours })
    }

    /// Letters across and rows down.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// The picture stretched over `width` by `height` pixels, each taking the colour of the letter it falls in.
    pub fn png(&self, width: u32, height: u32) -> Vec<u8> {
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                let letter = (y * self.height / height) * self.width + x * self.width / width;
                rgba.extend_from_slice(&self.colours[letter as usize]);
                rgba.push(255);
            }
        }
        png::encode(width, height, &rgba)
    }
}
