//! Minimal effect graph nodes for `CompositionEffectFactory`: the compositor only needs to be
//! told which Direct2D effect it is and what its properties are.
use windows::core::*;
use windows::Foundation::{IPropertyValue, PropertyValue};
use windows::UI::Composition::*;
use windows_collections::IIterable;
use windows::Graphics::Effects::{IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectSource_Impl, IGraphicsEffect_Impl};
use windows::Win32::Foundation::E_INVALIDARG;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::System::WinRT::Graphics::Direct2D::*;

pub enum Value {
    F32(f32),
    U32(u32),
}

/// The property path of `Effect::blur`'s amount in a `CompositionEffectBrush`.
pub const BLUR_PROPERTY: &str = "Blur.BlurAmount";

#[implement(IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectD2D1Interop)]
pub struct Effect {
    id: GUID,
    name: HSTRING,
    values: Vec<Value>,
    source: IGraphicsEffectSource,
}

impl Effect {
    pub fn saturation(source: IGraphicsEffectSource, amount: f32) -> IGraphicsEffect {
        Effect { id: CLSID_D2D1Saturation, name: h!("Saturation").clone(), values: vec![Value::F32(amount)], source }.into()
    }
    pub fn blur(source: IGraphicsEffectSource, sigma: f32) -> IGraphicsEffect {
        // Deviation, optimisation (balanced), border (hard: no transparent edge creeping in).
        Effect { id: CLSID_D2D1GaussianBlur, name: h!("Blur").clone(), values: vec![Value::F32(sigma), Value::U32(1), Value::U32(1)], source }.into()
    }
}

/// A Gaussian blur brush that the compositor can animate through `BLUR_PROPERTY`.
/// The source is a `CompositionSurfaceBrush` (a painted Layer or a visual surface).
pub fn blur_factory(c: &Compositor, sigma: f32) -> Result<CompositionEffectFactory> {
    let src = CompositionEffectSourceParameter::Create(h!("source"))?;
    let fx = Effect::blur(src.cast::<IGraphicsEffectSource>()?, sigma);
    let props: IIterable<HSTRING> = vec![HSTRING::from(BLUR_PROPERTY)].into();
    c.CreateEffectFactoryWithProperties(&fx, &props)
}

/// One blur brush over `source`, with a fixed initial amount.
pub fn blur_brush(c: &Compositor, source: &CompositionSurfaceBrush, sigma: f32) -> Result<CompositionEffectBrush> {
    let brush = blur_factory(c, sigma)?.CreateBrush()?;
    brush.SetSourceParameter(h!("source"), source)?;
    Ok(brush)
}

impl IGraphicsEffect_Impl for Effect_Impl {
    fn Name(&self) -> Result<HSTRING> {
        Ok(self.name.clone())
    }
    fn SetName(&self, _: &HSTRING) -> Result<()> {
        Ok(())
    }
}
impl IGraphicsEffectSource_Impl for Effect_Impl {}
impl IGraphicsEffectD2D1Interop_Impl for Effect_Impl {
    fn GetEffectId(&self) -> Result<GUID> {
        Ok(self.id)
    }
    fn GetNamedPropertyMapping(&self, name: &PCWSTR, index: *mut u32, mapping: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING) -> Result<()> {
        let key = unsafe { name.to_string().unwrap_or_default() };
        if self.id == CLSID_D2D1GaussianBlur && (key.eq_ignore_ascii_case("BlurAmount") || key.eq_ignore_ascii_case("StandardDeviation")) {
            unsafe {
                *index = 0;
                *mapping = GRAPHICS_EFFECT_PROPERTY_MAPPING_DIRECT;
            }
            return Ok(());
        }
        Err(E_INVALIDARG.into())
    }
    fn GetPropertyCount(&self) -> Result<u32> {
        Ok(self.values.len() as u32)
    }
    fn GetProperty(&self, i: u32) -> Result<IPropertyValue> {
        match self.values.get(i as usize) {
            Some(Value::F32(v)) => PropertyValue::CreateSingle(*v)?.cast(),
            Some(Value::U32(v)) => PropertyValue::CreateUInt32(*v)?.cast(),
            None => Err(E_INVALIDARG.into()),
        }
    }
    fn GetSource(&self, _: u32) -> Result<IGraphicsEffectSource> {
        Ok(self.source.clone())
    }
    fn GetSourceCount(&self) -> Result<u32> {
        Ok(1)
    }
}
