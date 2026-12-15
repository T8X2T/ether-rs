//! Zero-heap GPS NMEA-0183 streaming parser (`$GPRMC`/`$GNRMC`, `$GPGGA`/`$GNGGA`),
//! GPX trackpoint formatter (`/ether/gps/TRK_XXXX.GPX`), and capture geotag helper.

use core::fmt::Write;
use heapless::String;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpsBaud {
    B9600,
    B38400,
    B115200,
}

impl GpsBaud {
    pub const fn bps(self) -> u32 {
        match self {
            Self::B9600 => 9_600,
            Self::B38400 => 38_400,
            Self::B115200 => 115_200,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::B9600 => "9600",
            Self::B38400 => "38400",
            Self::B115200 => "115200",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::B9600 => Self::B38400,
            Self::B38400 => Self::B115200,
            Self::B115200 => Self::B9600,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GpsFix {
    pub valid: bool,
    pub lat_deg: f64,
    pub lon_deg: f64,
    pub alt_m: f32,
    pub speed_kmh: f32,
    pub sats: u8,
    pub fix_quality: u8,
    pub utc_hhmmss: [u8; 6],
    pub date_ddmmyy: [u8; 6],
    pub sentences_rx: u32,
}

impl GpsFix {
    pub const fn empty() -> Self {
        Self {
            valid: false,
            lat_deg: 0.0,
            lon_deg: 0.0,
            alt_m: 0.0,
            speed_kmh: 0.0,
            sats: 0,
            fix_quality: 0,
            utc_hhmmss: *b"000000",
            date_ddmmyy: *b"010126",
            sentences_rx: 0,
        }
    }
}

/// Validates an NMEA-0183 sentence checksum (`$...*HH`, XOR of all bytes between `$` and `*`).
pub fn verify_nmea_checksum(line: &str) -> bool {
    let trimmed = line.trim();
    let Some(rest) = trimmed.strip_prefix('$') else {
        return false;
    };
    let Some((body, hex)) = rest.rsplit_once('*') else {
        return false;
    };
    if hex.len() < 2 {
        return false;
    }
    let Ok(expected) = u8::from_str_radix(&hex[..2], 16) else {
        return false;
    };
    let mut xor: u8 = 0;
    for &b in body.as_bytes() {
        xor ^= b;
    }
    xor == expected
}

/// Converts NMEA `ddmm.mmmm` (lat) or `dddmm.mmmm` (lon) + hemisphere (`N`/`S`/`E`/`W`) to decimal degrees.
fn parse_nmea_coord(field: &str, hemi: &str, deg_digits: usize) -> Option<f64> {
    if field.len() < deg_digits + 2 {
        return None;
    }
    let deg = field.get(..deg_digits)?.parse::<f64>().ok()?;
    let min = field.get(deg_digits..)?.parse::<f64>().ok()?;
    let mut val = deg + (min / 60.0);
    if hemi == "S" || hemi == "W" {
        val = -val;
    }
    Some(val)
}

fn copy_digits6(field: &str, dst: &mut [u8; 6]) {
    let bytes = field.as_bytes();
    if bytes.len() >= 6 && bytes[..6].iter().all(|b| b.is_ascii_digit()) {
        dst.copy_from_slice(&bytes[..6]);
    }
}

/// Parses a single NMEA-0183 line (`$GPRMC`/`$GNRMC` or `$GPGGA`/`$GNGGA`) into `fix`.
/// Returns `true` if checksum was valid and a supported sentence was parsed.
pub fn parse_nmea_line(line: &str, fix: &mut GpsFix) -> bool {
    if !verify_nmea_checksum(line) {
        return false;
    }
    let trimmed = line.trim();
    let body = trimmed
        .strip_prefix('$')
        .and_then(|s| s.rsplit_once('*').map(|(b, _)| b))
        .unwrap_or("");
    let mut fields: [&str; 16] = [""; 16];
    let mut count = 0usize;
    for part in body.split(',') {
        if count < fields.len() {
            fields[count] = part;
            count += 1;
        }
    }
    if count < 10 {
        return false;
    }

    let tag = fields[0];
    if tag == "GPRMC" || tag == "GNRMC" {
        copy_digits6(fields[1], &mut fix.utc_hhmmss);
        let active = fields[2] == "A";
        fix.valid = active;
        if active {
            if let Some(lat) = parse_nmea_coord(fields[3], fields[4], 2) {
                fix.lat_deg = lat;
            }
            if let Some(lon) = parse_nmea_coord(fields[5], fields[6], 3) {
                fix.lon_deg = lon;
            }
            if let Ok(knots) = fields[7].parse::<f32>() {
                fix.speed_kmh = knots * 1.852;
            }
        }
        copy_digits6(fields[9], &mut fix.date_ddmmyy);
        fix.sentences_rx = fix.sentences_rx.saturating_add(1);
        true
    } else if tag == "GPGGA" || tag == "GNGGA" {
        copy_digits6(fields[1], &mut fix.utc_hhmmss);
        let qual = fields[6].parse::<u8>().unwrap_or(0);
        fix.fix_quality = qual;
        fix.sats = fields[7].parse::<u8>().unwrap_or(0);
        if qual > 0 {
            fix.valid = true;
            if let Some(lat) = parse_nmea_coord(fields[2], fields[3], 2) {
                fix.lat_deg = lat;
            }
            if let Some(lon) = parse_nmea_coord(fields[4], fields[5], 3) {
                fix.lon_deg = lon;
            }
            if let Ok(alt) = fields[9].parse::<f32>() {
                fix.alt_m = alt;
            }
        }
        fix.sentences_rx = fix.sentences_rx.saturating_add(1);
        true
    } else {
        false
    }
}

pub const GPX_HEADER: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<gpx version=\"1.1\" creator=\"ether-rs\">\n<trk><name>T-Embed Track</name><trkseg>\n";
#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub const GPX_FOOTER: &str = "</trkseg></trk>\n</gpx>\n";

/// Formats one GPX `<trkpt>` element for `fix` into `out` (zero-heap).
pub fn format_gpx_trkpt(fix: &GpsFix, out: &mut String<160>) {
    out.clear();
    let t = core::str::from_utf8(&fix.utc_hhmmss).unwrap_or("000000");
    let d = core::str::from_utf8(&fix.date_ddmmyy).unwrap_or("010126");
    let _ = writeln!(
        out,
        "<trkpt lat=\"{:.6}\" lon=\"{:.6}\"><ele>{:.1}</ele><time>20{}-{}-{}T{}:{}:{}Z</time></trkpt>",
        fix.lat_deg,
        fix.lon_deg,
        fix.alt_m,
        &d[4..6],
        &d[2..4],
        &d[0..2],
        &t[0..2],
        &t[2..4],
        &t[4..6]
    );
}

/// Formats a compact `# GPS: lat,lon,alt` comment line for tagging Sub-GHz / Wi-Fi captures.
#[allow(dead_code)]
pub fn format_gps_tag_comment(fix: &GpsFix, out: &mut String<64>) {
    out.clear();
    if fix.valid {
        let _ = writeln!(
            out,
            "# GPS: {:.6},{:.6},{:.1}m",
            fix.lat_deg, fix.lon_deg, fix.alt_m
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nmea_checksum_rmc_and_gga_parse_and_gpx_format() {
        let rmc = "$GPRMC,123519,A,4807.038,N,01131.000,E,022.4,084.4,230394,003.1,W*6A";
        let gga = "$GPGGA,123519,4807.038,N,01131.000,E,1,08,0.9,545.4,M,46.9,M,,*47";
        let bad = "$GPRMC,123519,A,4807.038,N,01131.000,E,022.4,084.4,230394,003.1,W*FF";

        assert!(verify_nmea_checksum(rmc));
        assert!(verify_nmea_checksum(gga));
        assert!(!verify_nmea_checksum(bad));

        let mut fix = GpsFix::empty();
        assert!(parse_nmea_line(rmc, &mut fix));
        assert!(fix.valid);
        assert!((fix.lat_deg - 48.1173).abs() < 0.0005);
        assert!((fix.lon_deg - 11.516667).abs() < 0.0005);
        assert!((fix.speed_kmh - 41.4848).abs() < 0.05);
        assert_eq!(&fix.utc_hhmmss, b"123519");
        assert_eq!(&fix.date_ddmmyy, b"230394");

        assert!(parse_nmea_line(gga, &mut fix));
        assert_eq!(fix.sats, 8);
        assert_eq!(fix.fix_quality, 1);
        assert!((fix.alt_m - 545.4).abs() < 0.1);
        assert_eq!(fix.sentences_rx, 2);

        let mut trk: String<160> = String::new();
        format_gpx_trkpt(&fix, &mut trk);
        assert!(trk.contains("lat=\"48.117300\""));
        assert!(trk.contains("lon=\"11.516667\""));
        assert!(trk.contains("<ele>545.4</ele>"));
        assert!(trk.contains("2094-03-23T12:35:19Z"));

        let mut tag: String<64> = String::new();
        format_gps_tag_comment(&fix, &mut tag);
        assert!(tag.starts_with("# GPS: 48.117300,11.516667,545.4m"));
    }
}
