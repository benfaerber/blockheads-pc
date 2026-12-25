use crate::picture::Picture;

fn rows(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| word.to_string()).collect()
}

/// The pixels of a PNG made by [`crate::png::encode`]: stored deflate blocks, a filter byte before each row.
fn pixels(png: &[u8], width: usize, height: usize) -> Vec<[u8; 4]> {
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()) as usize, width);
    assert_eq!(u32::from_be_bytes(png[20..24].try_into().unwrap()) as usize, height);
    let idat = png.windows(4).position(|w| w == b"IDAT").unwrap() + 4;
    let raw = &png[idat + 2 + 5..];
    let row = 1 + width * 4;
    (0..height)
        .flat_map(|y| (0..width).map(move |x| (y, x)))
        .map(|(y, x)| raw[y * row + 1 + x * 4..][..4].try_into().unwrap())
        .collect()
}

#[test]
fn a_picture_is_read_from_rows_and_from_rows_in_one_word() {
    let apart = Picture::drawn(&rows(&["wk", "rb"])).unwrap();
    assert_eq!(apart.size(), (2, 2));
    assert_eq!(Picture::drawn(&rows(&["wk/rb"])).unwrap(), apart);
    assert_eq!(Picture::drawn(&rows(&["wk/", "/rb"])).unwrap(), apart);
}

#[test]
fn a_picture_is_stretched_over_the_painting() {
    let png = Picture::drawn(&rows(&["wk", "rb"])).unwrap().png(4, 2);
    let white = [255, 255, 255, 255];
    let black = [0, 0, 0, 255];
    let red = [220, 40, 40, 255];
    let blue = [50, 90, 220, 255];
    assert_eq!(pixels(&png, 4, 2), [white, white, black, black, red, red, blue, blue]);
    let tall = Picture::drawn(&rows(&["w", "k"])).unwrap().png(1, 4);
    assert_eq!(pixels(&tall, 1, 4), [white, white, black, black]);
}

#[test]
fn a_picture_that_cannot_be_drawn_says_why() {
    assert_eq!(Picture::drawn(&[]).unwrap_err(), "the picture has no rows");
    assert_eq!(Picture::drawn(&rows(&["/"])).unwrap_err(), "the picture has no rows");
    assert_eq!(Picture::drawn(&rows(&["wkw", "wk"])).unwrap_err(), "row 2 has 2 letters and the first row 3");
    let unknown = Picture::drawn(&rows(&["ww", "w?"])).unwrap_err();
    assert!(unknown.starts_with("'?' in row 2 is no colour; the colours: w white, k black, "), "{unknown}");
    assert!(unknown.ends_with("f skin"), "{unknown}");
    let wide = "w".repeat(Picture::MOST + 1);
    assert_eq!(Picture::drawn(&rows(&[&wide])).unwrap_err(), "the picture is 97 wide and 1 high: 96 by 96 is the most");
    let high = vec!["w".to_string(); Picture::MOST + 1];
    assert_eq!(Picture::drawn(&high).unwrap_err(), "the picture is 1 wide and 97 high: 96 by 96 is the most");
    assert!(Picture::drawn(&vec!["w".repeat(Picture::MOST); Picture::MOST]).is_ok());
}
