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
    /// It fills the air instead of lying on the ground.
    pub is_gas: bool,
    /// Of a gas, how many kelvin warmer than the air it comes from outside
    /// the world: smoke rises for as long as it is warm.
    pub warmth: f32,
    /// Of a liquid, how fast it dries up: 1 as the world says
    /// ([`Settings::dry`](crate::Settings::dry)), 0 never.
    pub dries: f32,
    /// What it burns to, if it does.
    pub burns: Option<Burning>,
}

/// How a fluid burns.
#[derive(Clone, Debug, PartialEq)]
pub struct Burning {
    /// The gas it becomes. That comes as warm as it says ([`Fluid::warmth`]).
    pub into: FluidId,
    /// Cubic metres of that for each of this one.
    pub makes: f32,
    /// Of a liquid, the metres of depth that burn away in a second. Of a gas,
    /// the cubic metres in a second in each that is full of it.
    pub rate: f32,
    /// Metres a second a fire goes on to what is beside it.
    pub spreads: f32,
}

impl Fluid {
    /// A gas of this density. One like air has about 1.2.
    pub fn gas(name: &str, density: f32, warmth: f32) -> Self {
        Self {
            name: name.into(),
            density,
            viscosity: 1.5e-5,
            chezy: 40.0,
            is_gas: true,
            warmth,
            dries: 0.0,
            burns: None,
        }
    }

    pub fn water() -> Self {
        Self {
            name: "water".into(),
            density: 1000.0,
            viscosity: 1.0e-6,
            chezy: 40.0,
            is_gas: false,
            warmth: 0.0,
            dries: 1.0,
            burns: None,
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

    /// Adds one, and returns its id: those there keep theirs.
    ///
    /// # Panics
    /// With more fluids than an id can name.
    pub fn push(&mut self, fluid: Fluid) -> FluidId {
        assert!(self.0.len() < usize::from(u16::MAX), "too many fluids");
        self.0.push(fluid);
        FluidId((self.0.len() - 1) as u16)
    }

    /// Makes one another, but for what it is: a gas stays a gas.
    pub fn set(&mut self, id: FluidId, fluid: Fluid) {
        if let Some(old) = self.0.get_mut(usize::from(id.0)) {
            let is_gas = old.is_gas;
            *old = Fluid { is_gas, ..fluid };
        }
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn get(&self, id: FluidId) -> Option<&Fluid> {
        self.0.get(usize::from(id.0))
    }

    pub fn is_gas(&self, id: FluidId) -> bool {
        self.get(id).is_some_and(|fluid| fluid.is_gas)
    }

    pub fn find(&self, name: &str) -> Option<FluidId> {
        self.0.iter().position(|f| f.name == name).map(|i| FluidId(i as u16))
    }

    pub fn iter(&self) -> impl Iterator<Item = (FluidId, &Fluid)> {
        self.0.iter().enumerate().map(|(i, f)| (FluidId(i as u16), f))
    }
}
