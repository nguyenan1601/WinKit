//! Mốc thời gian dạng DOS dùng trong tệp ZIP.

use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::Time::{
    FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime, TIME_ZONE_INFORMATION,
};

/// Đổi thời gian ghi tệp sang cặp `(ngày, giờ)` DOS theo giờ địa phương, độ phân giải 2 giây.
///
/// `None` nếu năm địa phương nằm ngoài 1980–2107.
pub fn filetime_to_local_dos(last_write_100ns: u64) -> Option<(u16, u16)> {
    to_dos(last_write_100ns, None)
}

/// `zone` là `None` nghĩa là múi giờ hiện tại của máy.
fn to_dos(time_100ns: u64, zone: Option<&TIME_ZONE_INFORMATION>) -> Option<(u16, u16)> {
    let time = FILETIME {
        dwLowDateTime: time_100ns as u32,
        dwHighDateTime: (time_100ns >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    // SAFETY: mọi con trỏ trỏ tới biến cục bộ hoặc tham chiếu còn sống trong lời gọi. Hàm thứ hai áp
    // dụng giờ mùa hè đúng theo ngày của tệp, không phải theo ngày hôm nay.
    unsafe {
        FileTimeToSystemTime(&time, &mut utc).ok()?;
        SystemTimeToTzSpecificLocalTime(zone.map(|z| &raw const *z), &utc, &mut local).ok()?;
    }
    let year = local.wYear.checked_sub(1980).filter(|year| *year <= 127)?;
    let date = (year << 9) | (local.wMonth << 5) | local.wDay;
    let time = (local.wHour << 11) | (local.wMinute << 5) | (local.wSecond / 2);
    Some((date, time))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: u64 = 10_000_000;
    /// 1980-01-01 00:00:00 UTC.
    const DOS_EPOCH: u64 = 119_600_064_000_000_000;
    /// 2108-01-01 00:00:00 UTC.
    const DOS_END: u64 = DOS_EPOCH + 46_751 * 86_400 * SECOND;

    fn zone(bias_minutes: i32) -> TIME_ZONE_INFORMATION {
        TIME_ZONE_INFORMATION {
            Bias: bias_minutes,
            ..Default::default()
        }
    }

    fn utc(time: u64) -> Option<(u16, u16)> {
        to_dos(time, Some(&zone(0)))
    }

    #[test]
    fn range_is_1980_to_2107() {
        assert_eq!(utc(DOS_EPOCH), Some((0x0021, 0)));
        assert_eq!(utc(DOS_EPOCH - 1), None);
        // 2107-12-31 23:59:58
        assert_eq!(utc(DOS_END - 1), Some((0xFF9F, 0xBF7D)));
        assert_eq!(utc(DOS_END), None);
        assert_eq!(filetime_to_local_dos(0), None);
        assert_eq!(filetime_to_local_dos(u64::MAX), None);
    }

    #[test]
    fn seconds_round_down_to_even() {
        let at = |seconds| utc(DOS_EPOCH + seconds * SECOND).unwrap().1;
        assert_eq!([at(0), at(1), at(2), at(3), at(59)], [0, 0, 1, 1, 29]);
        assert_eq!(at(3_600 + 60), (1 << 11) | (1 << 5));
    }

    #[test]
    fn time_zone_shifts_the_day_and_the_range() {
        let vietnam = zone(-7 * 60);
        // 1979-12-31 20:00 UTC đã là 03:00 ngày 1980-01-01 ở Việt Nam.
        let time = DOS_EPOCH - 4 * 3_600 * SECOND;
        assert_eq!(utc(time), None);
        assert_eq!(to_dos(time, Some(&vietnam)), Some((0x0021, 3 << 11)));
        assert_eq!(to_dos(DOS_END - SECOND, Some(&vietnam)), None);
    }
}
