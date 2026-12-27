use crate::config::{Profile, Selection};
use crate::hid::InterfaceInfo;

pub const USB_BUS: u16 = 0x0003;

/// Return the first profile that matches this interface.
/// User profiles are ordered before the built-in fallback by `Config::parse`.
pub fn find_profile<'a>(profiles: &'a [Profile], interface: &InterfaceInfo) -> Option<&'a Profile> {
    profiles
        .iter()
        .find(|profile| profile_matches(profile, interface))
}

pub fn profile_matches(profile: &Profile, interface: &InterfaceInfo) -> bool {
    if interface.bus != USB_BUS || profile.vid != interface.vid || profile.pid != interface.pid {
        return false;
    }
    match &profile.selection {
        Selection::UsagePages(pages) => interface
            .top_level
            .iter()
            .any(|collection| pages.contains(&collection.usage_page)),
        Selection::Vendor => interface
            .top_level
            .iter()
            .any(|collection| (0xff00..=0xffff).contains(&collection.usage_page)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hid::CollectionUsage;
    use std::path::PathBuf;

    fn interface(vid: u16, pid: u16, pages: &[u16]) -> InterfaceInfo {
        InterfaceInfo {
            node: "hidraw6".to_string(),
            dev_path: PathBuf::from("/dev/hidraw6"),
            sysfs_path: PathBuf::from("/sys/class/hidraw/hidraw6"),
            bus: USB_BUS,
            vid,
            pid,
            hid_name: "test".to_string(),
            phys: String::new(),
            top_level: pages
                .iter()
                .map(|&usage_page| CollectionUsage {
                    usage_page,
                    usage: 0x61,
                })
                .collect(),
        }
    }

    #[test]
    fn matches_a87_vendor_pages_only() {
        let profiles = crate::config::builtin_profiles();
        let vendor = interface(0x373b, 0x111f, &[0xff60, 0xff59]);
        let keyboard = interface(0x373b, 0x111f, &[0x0001]);
        let a9 = interface(0x373b, 0x10c9, &[0xff60]);

        assert!(find_profile(&profiles, &vendor).is_some());
        assert!(find_profile(&profiles, &keyboard).is_none());
        assert!(find_profile(&profiles, &a9).is_none());
    }

    #[test]
    fn vendor_selection_matches_vendor_range_only() {
        let profile = Profile {
            name: "generic".to_string(),
            vid: 0x373b,
            pid: 0x111f,
            selection: Selection::Vendor,
        };
        assert!(profile_matches(
            &profile,
            &interface(0x373b, 0x111f, &[0xff03])
        ));
        assert!(!profile_matches(
            &profile,
            &interface(0x373b, 0x111f, &[0x000c])
        ));
    }

    #[test]
    fn first_matching_profile_wins() {
        let profiles = vec![
            Profile {
                name: "first".to_string(),
                vid: 0x373b,
                pid: 0x111f,
                selection: Selection::Vendor,
            },
            Profile {
                name: "second".to_string(),
                vid: 0x373b,
                pid: 0x111f,
                selection: Selection::UsagePages(vec![0xff60]),
            },
        ];
        let matched = find_profile(&profiles, &interface(0x373b, 0x111f, &[0xff60])).unwrap();
        assert_eq!(matched.name, "first");
    }

    #[test]
    fn non_usb_bus_is_ignored() {
        let profiles = crate::config::builtin_profiles();
        let mut info = interface(0x373b, 0x111f, &[0xff60]);
        info.bus = 0x0018;
        assert!(find_profile(&profiles, &info).is_none());
    }
}
