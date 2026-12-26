use super::{Key, Result, Size};
use librashader_reflect::reflect::semantics::{
    MemberOffset, ShaderReflection, UniqueSemantics as Value,
};
use std::collections::HashMap;

pub(super) struct Frame {
    pub output: Size,
    pub final_pass: bool,
    pub viewport: Size,
    pub count: u32,
    pub rotation: crate::Rotation,
    pub aspect: f32,
}

struct Block {
    binding: u32,
    buffer: wgpu::Buffer,
    bytes: Vec<u8>,
}

impl Block {
    fn new(device: &wgpu::Device, binding: u32, size: u32) -> Result<Self> {
        let size = size
            .checked_next_multiple_of(16)
            .ok_or("invalid Slang uniform buffer size")?;
        if size == 0 || size as u64 > device.limits().max_uniform_buffer_binding_size {
            return Err("invalid Slang uniform buffer size".into());
        }
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Slang uniforms"),
            size: size.into(),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::UNIFORM,
            mapped_at_creation: false,
        });
        Ok(Self {
            binding,
            buffer,
            bytes: vec![0; size as usize],
        })
    }
}

#[derive(Default)]
pub(super) struct Uniforms {
    // Slang allows the same semantic to occur in both blocks. The compiler
    // lowers push constants to a second UBO with a reflected binding.
    blocks: [Option<Block>; 2],
    fields: Vec<(Value, MemberOffset)>,
    sizes: Vec<(Key, MemberOffset)>,
}

fn dimensions((w, h): Size) -> [f32; 4] {
    let (w, h) = (w as f32, h as f32);
    [w, h, 1. / w, 1. / h]
}

impl Uniforms {
    pub fn new(
        device: &wgpu::Device,
        reflection: &ShaderReflection,
        parameters: &HashMap<String, f32>,
    ) -> Result<Self> {
        let mut uniforms = Self::default();
        if let Some(ubo) = &reflection.ubo {
            uniforms.blocks[0] = Some(Block::new(device, ubo.binding, ubo.size)?);
        }
        if let Some(push) = &reflection.push_constant {
            uniforms.blocks[1] = Some(Block::new(
                device,
                push.binding.ok_or("missing Slang push binding")?,
                push.size,
            )?);
        }
        let meta = &reflection.meta;
        for (id, field) in &meta.parameter_meta {
            let value = parameters
                .get(id.as_str())
                .ok_or_else(|| format!("unknown shader parameter {id}"))?;
            uniforms.write(field.offset, *value)?;
        }
        uniforms.fields = meta
            .unique_meta
            .iter()
            .map(|(key, v)| (*key, v.offset))
            .collect();
        uniforms.sizes = meta
            .texture_size_meta
            .iter()
            .map(|(key, v)| (*key, v.offset))
            .collect();
        Ok(uniforms)
    }

    pub fn buffers(&self) -> impl Iterator<Item = (u32, &wgpu::Buffer)> {
        self.blocks.iter().flatten().map(|b| (b.binding, &b.buffer))
    }

    fn write(&mut self, offset: MemberOffset, value: impl bytemuck::Pod) -> Result<()> {
        let bytes = bytemuck::bytes_of(&value);
        for (block, start) in self.blocks.iter_mut().zip([offset.ubo, offset.push]) {
            if let Some(start) = start {
                block
                    .as_mut()
                    .and_then(|b| b.bytes.get_mut(start..start + bytes.len()))
                    .ok_or("Slang uniform outside reflected block")?
                    .copy_from_slice(bytes);
            }
        }
        Ok(())
    }

    pub fn update(
        &mut self,
        queue: &wgpu::Queue,
        frame: Frame,
        size: impl Fn(Key) -> Size,
    ) -> Result<()> {
        for i in 0..self.sizes.len() {
            let (key, offset) = self.sizes[i];
            self.write(offset, dimensions(size(key)))?;
        }
        for i in 0..self.fields.len() {
            let (key, offset) = self.fields[i];
            match key {
                Value::MVP if !frame.final_pass => self.write(
                    offset,
                    [
                        1f32, 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
                    ],
                )?,
                Value::MVP => self.write(
                    offset,
                    [
                        2f32, 0., 0., 0., 0., 2., 0., 0., 0., 0., 1., 0., -1., -1., 0., 1.,
                    ],
                )?,
                Value::Output => self.write(offset, dimensions(frame.output))?,
                Value::FinalViewport => self.write(offset, dimensions(frame.viewport))?,
                Value::FrameCount => self.write(offset, frame.count)?,
                Value::Rotation => self.write(offset, frame.rotation.turns())?,
                Value::OriginalAspectRotated if frame.rotation.turns() % 2 == 1 => {
                    self.write(offset, frame.aspect.recip())?
                }
                Value::OriginalAspect | Value::OriginalAspectRotated => {
                    self.write(offset, frame.aspect)?
                }
                Value::FrameDirection | Value::TotalSubFrames | Value::CurrentSubFrame => {
                    self.write(offset, 1u32)?
                }
                Value::OriginalFPS => self.write(offset, 60f32)?,
                Value::FrameTimeDelta => self.write(offset, 16667u32)?,
                Value::BrightnessNits => self.write(offset, 200f32)?,
                // SDR, no subpixel override or motion sensors: leave zero initialized.
                _ => (),
            }
        }
        for block in self.blocks.iter().flatten() {
            queue.write_buffer(&block.buffer, 0, &block.bytes);
        }
        Ok(())
    }
}
