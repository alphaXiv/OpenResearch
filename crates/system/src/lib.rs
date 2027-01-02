mod bash;
pub mod clock;
mod config;
mod data_dir;
mod editors;
pub mod error;
mod file_lock;
pub mod git;
pub mod holds;
mod invocation;
mod keychain;
pub mod lease;
pub mod output;
pub mod paths;
pub mod process;
pub mod schema;
mod secret_files;
mod session;
pub mod settings;
pub mod shell_env;
mod ssh_session;
mod synced_env;
pub mod usage;

pub use user_env::net;

pub mod lock {
    pub use crate::data_dir::{
        acquire_data_dir_move_lock, acquire_data_dir_read_lock, data_dir_move_lock_path,
        lifecycle_lock_path_in, open_lifecycle_lock, open_lifecycle_lock_at,
        open_lifecycle_lock_in, DataDirMoveLock,
    };
    pub use crate::file_lock::FileLock;
}

pub mod secrets {
    pub use crate::keychain::{kaggle_token, load, save, set_kaggle_token, Answers};
    pub use crate::secret_files::find_secret;
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn iso8601_utc(ms: i64) -> String {
    let ms = ms.max(0);
    let secs = ms / 1000;
    let millis = ms % 1000;
    let days = secs.div_euclid(86_400);
    let tod = secs.rem_euclid(86_400);
    let (hh, mm, ss) = (tod / 3600, (tod % 3600) / 60, tod % 60);

    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };

    format!("{year:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}.{millis:03}Z")
}

pub fn parse_iso_ms(stamp: &str) -> Option<i64> {
    let (date, rest) = stamp.split_once('T')?;
    let mut date = date.split('-');
    let (year, month, day) = (
        date.next()?.parse::<i64>().ok()?,
        date.next()?.parse::<i64>().ok()?,
        date.next()?.parse::<i64>().ok()?,
    );
    let time = rest.strip_suffix('Z').unwrap_or(rest);
    let (time, millis) = match time.split_once('.') {
        Some((time, fraction)) => {
            let digits: String = fraction.chars().take(3).collect();
            if !fraction.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            (time, format!("{digits:0<3}").parse::<i64>().ok()?)
        }
        None => (time, 0),
    };
    if !time.chars().all(|c| c.is_ascii_digit() || c == ':') {
        return None;
    }
    let mut time = time.split(':');
    let (hour, minute, second) = (
        time.next()?.parse::<i64>().ok()?,
        time.next()?.parse::<i64>().ok()?,
        time.next()?.parse::<i64>().ok()?,
    );
    let days = days_from_civil(year, month, day);
    Some(((days * 24 + hour) * 60 + minute) * 60_000 + second * 1000 + millis)
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let day_of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}
