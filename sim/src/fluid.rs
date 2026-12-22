//! The fluids a world knows, and how each one flows.

/// A fluid of the world's [`Fluids`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FluidId(pub u16);

/// How a fluid flows. What it looks like, reacts with or yields when harvested
/// belongs to whoever owns the fluid's asset.
#[derive(Clone, Debug, PartialEq)]
pub struct Fluid {
    pub name: String,
    /// Kilograms per cubic metre.
    pub density: f32,
    /// Kinematic viscosity in m^2/s. Water is 1e-6, honey 1e-2, lava about 1.
    pub viscosity: f32,
    /// The Chezy coefficient of the ground's drag, in m^(1/2)/s. Rough open
    /// ground is about 40; higher runs freer.
    pub chezy: f32,
}

impl Fluid {
    pub fn water() -> Self {
        Self {
            name: "water".into(),
            density: 1000.0,
            viscosity: 1.0e-6,
            chezy: 40.0,
        }
    }
}

/// Every fluid of a world. An id is a position in this list.
#[derive(Clone, Debug, PartialEq)]
pub struct Fluids(Vec<Fluid>);

impl Fluids {
    /// # Panics
    /// With more fluids than an id can name.
    pub fn new(fluids: Vec<Fluid>) -> Self {
        assert!(
            fluids.len() <= usize::from(u16::MAX),
            "too many fluids: {}",
            fluids.len()
        );
        Self(fluids)
    }

    pub fn get(&self, id: FluidId) -> Option<&Fluid> {
        self.0.get(usize::from(id.0))
    }

    pub fn find(&self, name: &str) -> Option<FluidId> {
        self.0.iter().position(|f| f.name == name).map(|i| FluidId(i as u16))
    }

    pub fn iter(&self) -> impl Iterator<Item = (FluidId, &Fluid)> {
        self.0.iter().enumerate().map(|(i, f)| (FluidId(i as u16), f))
    }
}
