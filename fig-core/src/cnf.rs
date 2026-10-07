//! SYSTEM.CNF (psx-spx "CDROM File Playstation EXE and SYSTEM.CNF"): the boot file, its
//! argument, and the kernel's TCB, EVENT and STACK settings (hex).

/// The defaults when a key (or the whole file) is missing: "TCB = 4" (psx-spx "Thread
/// Functions"), "EVENT = 10" hex (psx-spx "Event Functions"), STACK = 801FFF00h (the default
/// stacktop, psx-spx "Memory Map").
pub const DEFAULT_TCB: u32 = 4;
pub const DEFAULT_EVENT: u32 = 0x10;
pub const DEFAULT_STACK: u32 = 0x801F_FF00;
/// The boot file of a disc without SYSTEM.CNF.
pub const DEFAULT_BOOT: &str = "cdrom:\\PSX.EXE;1";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemCnf {
    /// The boot path as written, device included (`cdrom:\SLUS_007.67;1`).
    pub boot: String,
    /// The optional argument after the path (copied to 00000180h, at most 128 bytes).
    pub arg: String,
    pub tcb: u32,
    pub event: u32,
    pub stack: u32,
}

impl Default for SystemCnf {
    fn default() -> SystemCnf {
        SystemCnf { boot: DEFAULT_BOOT.into(), arg: String::new(), tcb: DEFAULT_TCB, event: DEFAULT_EVENT, stack: DEFAULT_STACK }
    }
}

fn hex(v: &str) -> Option<u32> {
    let v = v.trim();
    let v = v.strip_prefix("0x").or_else(|| v.strip_prefix("0X")).unwrap_or(v);
    let digits: String = v.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
    u32::from_str_radix(&digits, 16).ok()
}

impl SystemCnf {
    /// Parses the text. Lines end in CR LF, CR or LF; keys are case-insensitive; text after a
    /// `;` that follows whitespace is a comment (the boot path's own `;1` is kept).
    pub fn parse(text: &[u8]) -> SystemCnf {
        let mut cnf = SystemCnf::default();
        let text = String::from_utf8_lossy(text);
        for line in text.split(['\r', '\n']) {
            let line = line.trim_matches(|c: char| c.is_whitespace() || c == '\0');
            let Some((key, value)) = line.split_once('=') else { continue };
            let value = value.trim();
            match key.trim().to_ascii_uppercase().as_str() {
                "BOOT" => {
                    let mut words = value.split_whitespace();
                    if let Some(path) = words.next() {
                        cnf.boot = path.to_string();
                        let rest: Vec<&str> = words.take_while(|w| !w.starts_with(';')).collect();
                        cnf.arg = rest.join(" ");
                    }
                }
                "TCB" => cnf.tcb = hex(value).unwrap_or(cnf.tcb),
                "EVENT" => cnf.event = hex(value).unwrap_or(cnf.event),
                "STACK" => cnf.stack = hex(value).unwrap_or(cnf.stack),
                _ => {}
            }
        }
        cnf
    }

    /// The boot path on the disc, without the device (`SLUS_007.67;1`, `EXE\SCUS_946.06;1`).
    pub fn boot_path(&self) -> &str {
        let p = self.boot.split_once(':').map_or(self.boot.as_str(), |(_, p)| p);
        p.trim_start_matches(['\\', '/'])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn psx_spx_example() {
        let c = SystemCnf::parse(
            b"BOOT = cdrom:\\abcd_123.45;1 arg ;boot exe\r\nTCB = 4 ;HEX\r\nEVENT = 10\r\nSTACK = 801FFF00 ;HEX (=memtop-256)\r\n",
        );
        assert_eq!(c.boot, "cdrom:\\abcd_123.45;1");
        assert_eq!(c.arg, "arg");
        assert_eq!((c.tcb, c.event, c.stack), (4, 0x10, 0x801F_FF00));
        assert_eq!(c.boot_path(), "abcd_123.45;1");
    }

    #[test]
    fn missing_keys_keep_the_defaults_and_odd_spacing_parses() {
        let c = SystemCnf::parse(b"BOOT=cdrom:SLUS_123.45;1\nstack = 801fff00\n\0\0");
        assert_eq!(c.boot_path(), "SLUS_123.45;1");
        assert_eq!((c.tcb, c.event, c.stack, c.arg.as_str()), (4, 0x10, 0x801F_FF00, ""));
        let c = SystemCnf::parse(b"BOOT = cdrom:\\EXE\\SCUS_946.06;1\rTCB=8\rEVENT=20\r");
        assert_eq!((c.boot_path(), c.tcb, c.event), ("EXE\\SCUS_946.06;1", 8, 0x20));
        assert_eq!(SystemCnf::parse(b"").boot_path(), "PSX.EXE;1");
    }
}
