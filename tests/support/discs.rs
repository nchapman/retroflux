use std::io::Read;
use std::path::PathBuf;

use retroflux_sdk::{
    AvInfo, CoreError, CoreInfo, DiscContent, DiscControl, DiscDrive, DiscImage, Emulator,
    FrameContext, Geometry, LoadConfig, LoadContent, Step,
};

pub struct Changer<const FILE: bool, const EDITABLE: bool = false> {
    slots: Vec<Option<(PathBuf, String)>>,
    selected: Option<u32>,
    open: bool,
    enabled: bool,
    bad_av: bool,
}

impl<const FILE: bool, const EDITABLE: bool> Emulator for Changer<FILE, EDITABLE> {
    const INFO: CoreInfo = CoreInfo {
        name: "Changer",
        version: "1",
        extensions: &["bin", "m3u"],
        supports_no_content: true,
    };
    const NEED_FULLPATH: bool = FILE;
    const DISC_CONTROL: DiscControl = if EDITABLE {
        DiscControl::Editable
    } else {
        DiscControl::Fixed
    };
    const SAVE_RAM_BYTES: usize = 1;
    const STATE_BYTES: usize = if FILE || EDITABLE { 0 } else { 2 };

    fn serialize(&self, bytes: &mut [u8]) -> Result<(), CoreError> {
        bytes[0] = u8::from(self.open);
        bytes[1] = self.selected.map_or(255, |i| i as u8);
        Ok(())
    }

    fn unserialize(&mut self, bytes: &[u8]) -> Result<(), CoreError> {
        let index = u32::from(bytes[1]);
        if bytes[0] > 1 || (index != 255 && self.image(index).is_none()) {
            return Err("invalid tray state".into());
        }
        self.open = bytes[0] != 0;
        self.selected = (index != 255).then_some(index);
        Ok(())
    }

    fn load(content: LoadContent<'_>, _: LoadConfig<'_>) -> Result<Self, CoreError> {
        let enabled = !matches!(content, LoadContent::Bytes(_));
        let slots = if let LoadContent::Path(mut image) = content {
            // Synthetic playlist: each line names a slot, not a file to open.
            let mut list = String::new();
            image.file.read_to_string(&mut list)?;
            list.lines()
                .map(|label| Some((image.source.with_file_name(label), label.into())))
                .collect()
        } else {
            vec![
                Some(("one.bin".into(), "Début".into())),
                Some(("two.bin".into(), "End".into())),
            ]
        };
        Ok(Self {
            slots,
            selected: Some(0),
            open: false,
            enabled,
            bad_av: false,
        })
    }
    fn disc_drive(&mut self) -> Option<&mut dyn DiscDrive> {
        self.enabled.then_some(self)
    }
    fn av_info(&self) -> AvInfo {
        AvInfo {
            geometry: Geometry {
                width: if self.bad_av { 2 } else { 1 },
                height: 1,
                aspect_ratio: None,
            },
            frames_per_second: 60.,
            sample_rate_hz: 48000.,
        }
    }
    fn reset(&mut self) -> Result<(), CoreError> {
        Ok(())
    }
    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        frame.save_ram()[0].set(self.selected.map_or(255, |i| i as u8));
        Ok(if self.slots.is_empty() {
            Step::Shutdown
        } else {
            Step::Continue
        })
    }
}

impl<const FILE: bool, const EDITABLE: bool> DiscDrive for Changer<FILE, EDITABLE> {
    fn count(&self) -> u32 {
        self.slots.len() as u32
    }
    fn ejected(&self) -> bool {
        self.open
    }
    fn selected(&self) -> Option<u32> {
        self.selected
    }
    fn image(&self, index: u32) -> Option<DiscImage<'_>> {
        let (path, label) = self.slots.get(index as usize)?.as_ref()?;
        Some(DiscImage {
            path: path.to_str(),
            label: Some(label),
        })
    }
    fn set_ejected(&mut self, open: bool) -> Result<(), CoreError> {
        assert_ne!(open, self.open);
        if !open
            && self
                .selected
                .is_some_and(|i| self.image(i).unwrap().label == Some("busy"))
        {
            return Err("busy".into());
        }
        self.open = open;
        Ok(())
    }
    fn select(&mut self, index: Option<u32>) -> Result<(), CoreError> {
        assert!(self.open);
        assert_ne!(index, self.selected);
        self.selected = index;
        Ok(())
    }
    fn set_initial(&mut self, index: u32) -> Result<(), CoreError> {
        self.open = false;
        self.selected = Some(index);
        Ok(())
    }
    fn add(&mut self) -> Result<(), CoreError> {
        self.slots.push(None);
        Ok(())
    }
    fn replace(&mut self, index: u32, content: DiscContent<'_>) -> Result<(), CoreError> {
        assert!(self.open);
        let (path, label) = match content {
            DiscContent::Bytes { data: [], .. } => return Err("missing disc bytes".into()),
            DiscContent::Bytes { data, path } => (
                PathBuf::from(path.unwrap_or_default()),
                std::str::from_utf8(data)?.to_owned(),
            ),
            DiscContent::File(mut image) => {
                let mut label = String::new();
                image.file.read_to_string(&mut label)?;
                (image.source, label)
            }
        };
        self.bad_av = label == "resize";
        self.slots[index as usize] = Some((path, label));
        Ok(())
    }
    fn remove(&mut self, index: u32) -> Result<(), CoreError> {
        assert!(self.open);
        self.slots.remove(index as usize);
        self.selected = match self.selected {
            Some(i) if i == index => None,
            Some(i) if i > index => Some(i - 1),
            other => other,
        };
        Ok(())
    }
}
