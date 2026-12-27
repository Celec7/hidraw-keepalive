use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const MAX_DESCRIPTOR_LEN: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectionUsage {
    pub usage_page: u16,
    pub usage: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceInfo {
    pub node: String,
    pub dev_path: PathBuf,
    pub sysfs_path: PathBuf,
    pub bus: u16,
    pub vid: u16,
    pub pid: u16,
    pub hid_name: String,
    pub phys: String,
    pub top_level: Vec<CollectionUsage>,
}

#[derive(Debug)]
pub struct ScanItem {
    pub node: String,
    pub result: Result<InterfaceInfo, String>,
}

/// Enumerate `/sys/class/hidraw/hidraw*` and probe each node.
/// A missing `class/hidraw` directory is treated as an empty device list.
pub fn scan_hidraw(sysfs_root: &Path, dev_root: &Path) -> io::Result<Vec<ScanItem>> {
    let class_dir = sysfs_root.join("class").join("hidraw");
    let entries = match fs::read_dir(&class_dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err),
    };

    let mut names = Vec::new();
    for entry in entries {
        let entry = entry?;
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        if name.starts_with("hidraw") {
            names.push(name.to_string());
        }
    }
    names.sort();

    let mut items = Vec::with_capacity(names.len());
    for name in names {
        let result = probe_interface(sysfs_root, dev_root, &name);
        items.push(ScanItem { node: name, result });
    }
    Ok(items)
}

fn probe_interface(
    sysfs_root: &Path,
    dev_root: &Path,
    node: &str,
) -> Result<InterfaceInfo, String> {
    let sysfs_path = sysfs_root.join("class").join("hidraw").join(node);
    let uevent_path = sysfs_path.join("device").join("uevent");
    let descriptor_path = sysfs_path.join("device").join("report_descriptor");

    let uevent = fs::read_to_string(&uevent_path)
        .map_err(|err| format!("read {}: {err}", uevent_path.display()))?;
    let parsed = parse_uevent(&uevent)?;

    let descriptor = fs::read(&descriptor_path)
        .map_err(|err| format!("read {}: {err}", descriptor_path.display()))?;
    let top_level = parse_top_level_collections(&descriptor)
        .map_err(|err| format!("parse report_descriptor: {err}"))?;

    Ok(InterfaceInfo {
        node: node.to_string(),
        dev_path: dev_root.join(node),
        sysfs_path,
        bus: parsed.bus,
        vid: parsed.vid,
        pid: parsed.pid,
        hid_name: parsed.hid_name,
        phys: parsed.phys,
        top_level,
    })
}

struct UeventInfo {
    bus: u16,
    vid: u16,
    pid: u16,
    hid_name: String,
    phys: String,
}

fn parse_uevent(uevent: &str) -> Result<UeventInfo, String> {
    let mut hid_id = None;
    let mut hid_name = String::new();
    let mut phys = String::new();

    for line in uevent.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key {
            "HID_ID" => hid_id = Some(value.trim().to_string()),
            "HID_NAME" => hid_name = value.trim().to_string(),
            "HID_PHYS" => phys = value.trim().to_string(),
            _ => {}
        }
    }

    let hid_id = hid_id.ok_or_else(|| "missing HID_ID in uevent".to_string())?;
    let mut parts = hid_id.split(':');
    let bus = parts
        .next()
        .ok_or_else(|| format!("malformed HID_ID {hid_id:?}"))?;
    let vid = parts
        .next()
        .ok_or_else(|| format!("malformed HID_ID {hid_id:?}"))?;
    let pid = parts
        .next()
        .ok_or_else(|| format!("malformed HID_ID {hid_id:?}"))?;
    if parts.next().is_some() {
        return Err(format!("malformed HID_ID {hid_id:?}"));
    }

    let parse_part = |part: &str, field: &str| {
        u16::from_str_radix(part, 16).map_err(|_| format!("invalid {field} in HID_ID {hid_id:?}"))
    };

    Ok(UeventInfo {
        bus: parse_part(bus, "bus")?,
        vid: parse_part(vid, "vendor")?,
        pid: parse_part(pid, "product")?,
        hid_name,
        phys,
    })
}

/// Parse the HID report descriptor's top-level application collections.
///
/// Only collection usage pages/ids are needed: the daemon matches interfaces by
/// their top-level usage page, never by `hidrawN` numbering.
pub fn parse_top_level_collections(descriptor: &[u8]) -> Result<Vec<CollectionUsage>, String> {
    if descriptor.is_empty() {
        return Err("empty report descriptor".to_string());
    }
    if descriptor.len() > MAX_DESCRIPTOR_LEN {
        return Err(format!(
            "report descriptor too large ({} bytes)",
            descriptor.len()
        ));
    }

    let mut offset = 0usize;
    let mut depth = 0usize;
    let mut global_usage_page: u16 = 0;
    let mut local_usages: Vec<(u16, u32)> = Vec::new();
    let mut collections = Vec::new();

    while offset < descriptor.len() {
        let prefix = descriptor[offset];
        offset += 1;

        // Long item: 0xFE, data size, long item tag, data..
        if prefix == 0xFE {
            if offset + 2 > descriptor.len() {
                return Err("truncated long item".to_string());
            }
            let data_size = descriptor[offset] as usize;
            if offset + 2 + data_size > descriptor.len() {
                return Err("truncated long item payload".to_string());
            }
            offset += 2 + data_size;
            continue;
        }

        let size = match prefix & 0x03 {
            0 => 0usize,
            1 => 1,
            2 => 2,
            _ => 4,
        };
        let item_type = (prefix >> 2) & 0x03;
        let tag = (prefix >> 4) & 0x0f;

        if offset + size > descriptor.len() {
            return Err(format!(
                "truncated item at offset {} (needs {size} bytes)",
                offset - 1
            ));
        }
        let data = &descriptor[offset..offset + size];
        offset += size;
        let raw: u32 = match size {
            0 => 0,
            1 => data[0] as u32,
            2 => u16::from_le_bytes([data[0], data[1]]) as u32,
            4 => u32::from_le_bytes([data[0], data[1], data[2], data[3]]),
            _ => unreachable!(),
        };

        match (item_type, tag) {
            // Global: Usage Page
            (1, 0) => {
                global_usage_page = (raw & 0xffff) as u16;
            }
            // Local: Usage / Usage Minimum / Usage Maximum
            (2, 0) | (2, 1) | (2, 2) => {
                let (page, usage) = if size == 4 {
                    ((raw >> 16) as u16, raw & 0xffff)
                } else {
                    (global_usage_page, raw)
                };
                local_usages.push((page, usage));
            }
            // Main: Collection
            (0, 0x0a) => {
                if depth == 0 {
                    let (usage_page, usage) = local_usages
                        .first()
                        .copied()
                        .unwrap_or((global_usage_page, 0));
                    collections.push(CollectionUsage { usage_page, usage });
                }
                depth += 1;
            }
            // Main: End Collection
            (0, 0x0c) => {
                if depth == 0 {
                    return Err("unbalanced End Collection".to_string());
                }
                depth -= 1;
            }
            _ => {}
        }

        // Local items are cleared after every Main item (type 0).
        if item_type == 0 {
            local_usages.clear();
        }
    }

    if depth != 0 {
        return Err(format!("unbalanced collection nesting ({depth} unclosed)"));
    }
    if collections.is_empty() {
        return Err("no top-level collections found".to_string());
    }
    Ok(collections)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    const A87_FF60: &str = "0660ff0961a1010962150026ff009520750881020963150026ff00952075089102c0";
    const A87_FF59: &str = "0659ff0961a1010962150026ff009540750881020963150026ff00954075089102c0";
    const A9_KEYBOARD: &str = "05010906a1010508190129031500250175019503910295059101050719e029e715002501750195088102750895018101050719002aff00150026ff0075089505810005ff0903750895018102c0";

    fn hex(text: &str) -> Vec<u8> {
        assert_eq!(text.len() % 2, 0);
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn parses_real_a87_vendor_descriptors() {
        let ff60 = parse_top_level_collections(&hex(A87_FF60)).unwrap();
        assert_eq!(
            ff60,
            vec![CollectionUsage {
                usage_page: 0xff60,
                usage: 0x61
            }]
        );

        let ff59 = parse_top_level_collections(&hex(A87_FF59)).unwrap();
        assert_eq!(
            ff59,
            vec![CollectionUsage {
                usage_page: 0xff59,
                usage: 0x61
            }]
        );
    }

    #[test]
    fn a9_nested_vendor_usage_is_not_top_level() {
        let collections = parse_top_level_collections(&hex(A9_KEYBOARD)).unwrap();
        assert_eq!(
            collections,
            vec![CollectionUsage {
                usage_page: 0x0001,
                usage: 0x0006
            }]
        );
        assert!(!collections.iter().any(|c| c.usage_page == 0xff03));
    }

    #[test]
    fn parses_extended_usage_and_ignores_long_items() {
        // Usage Page 0x0001, Usage 0x0006, Collection, Long item, End Collection
        let descriptor = [
            0x05, 0x01, 0x09, 0x06, 0xa1, 0x01, // top-level collection
            0xfe, 0x02, 0x00, 0xaa, 0xbb, // long item (ignored)
            0xc0, // end collection
        ];
        let collections = parse_top_level_collections(&descriptor).unwrap();
        assert_eq!(collections[0].usage_page, 1);
        assert_eq!(collections[0].usage, 6);

        // Extended 32-bit local usage: high 16 = next usage page, low 16 = usage id
        let extended = [0x0b, 0x00, 0x00, 0x60, 0xff, 0xa1, 0x01, 0xc0];
        let collections = parse_top_level_collections(&extended).unwrap();
        assert_eq!(
            collections,
            vec![CollectionUsage {
                usage_page: 0xff60,
                usage: 0x0000
            }]
        );
    }

    #[test]
    fn rejects_truncated_or_unbalanced_descriptors() {
        assert!(parse_top_level_collections(&[]).is_err());
        assert!(parse_top_level_collections(&[0x06, 0x60]).is_err());
        assert!(parse_top_level_collections(&[0x05, 0x01, 0x09, 0x06, 0xa1, 0x01]).is_err());
        assert!(parse_top_level_collections(&[0xc0]).is_err());
        assert!(parse_top_level_collections(&[0x05, 0x01, 0x09, 0x06]).is_err());
    }

    fn unique_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "hidraw-keepalive-{label}-{}-{nanos}",
            std::process::id()
        ))
    }

    #[test]
    fn scans_fake_sysfs_and_skips_broken_nodes() {
        let sysfs = unique_temp_dir("sysfs");
        let dev = unique_temp_dir("dev");
        let good = sysfs
            .join("class")
            .join("hidraw")
            .join("hidraw6")
            .join("device");
        fs::create_dir_all(&good).unwrap();
        fs::write(
            good.join("uevent"),
            "HID_ID=0003:0000373B:0000111F\nHID_NAME=ATK A87Pro\nHID_PHYS=usb-test/input3\n",
        )
        .unwrap();
        fs::write(good.join("report_descriptor"), hex(A87_FF60)).unwrap();

        let bad = sysfs
            .join("class")
            .join("hidraw")
            .join("hidraw7")
            .join("device");
        fs::create_dir_all(&bad).unwrap();
        fs::write(bad.join("uevent"), "HID_ID=broken\n").unwrap();

        let items = scan_hidraw(&sysfs, &dev).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].node, "hidraw6");
        let info = items[0].result.as_ref().unwrap();
        assert_eq!((info.bus, info.vid, info.pid), (3, 0x373b, 0x111f));
        assert_eq!(info.hid_name, "ATK A87Pro");
        assert_eq!(info.dev_path, dev.join("hidraw6"));
        assert_eq!(info.top_level[0].usage_page, 0xff60);
        assert!(items[1].result.is_err());

        fs::remove_dir_all(&sysfs).unwrap();
    }
}
