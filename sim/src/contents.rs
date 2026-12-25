//! An exact amount of one or more fluids mixed together: what a bucket, a body
//! or a transfer holds.

use crate::fluid::FluidId;
use crate::units::Amount;

/// Fluids and how much of each, in the order of their ids. No part is zero.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Contents(Vec<(FluidId, Amount)>);

impl Contents {
    pub fn of(fluid: FluidId, amount: Amount) -> Self {
        let mut contents = Self::default();
        contents.add(fluid, amount);
        contents
    }

    pub fn total(&self) -> Amount {
        self.0.iter().map(|part| part.1).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn amount(&self, fluid: FluidId) -> Amount {
        self.0
            .iter()
            .find(|part| part.0 == fluid)
            .map_or(Amount::ZERO, |part| part.1)
    }

    pub fn parts(&self) -> impl Iterator<Item = (FluidId, Amount)> + '_ {
        self.0.iter().copied()
    }

    /// The fluid there is most of.
    pub fn main(&self) -> Option<FluidId> {
        self.0.iter().max_by_key(|part| part.1).map(|part| part.0)
    }

    /// Adds an amount, which may be negative while the part stays positive or
    /// goes to zero.
    pub fn add(&mut self, fluid: FluidId, amount: Amount) {
        if amount.is_zero() {
            return;
        }
        match self.0.binary_search_by_key(&fluid, |part| part.0) {
            Ok(at) => {
                self.0[at].1 += amount;
                if self.0[at].1.is_zero() {
                    self.0.remove(at);
                }
            }
            Err(at) => self.0.insert(at, (fluid, amount)),
        }
    }

    pub fn add_all(&mut self, other: &Self) {
        for (fluid, amount) in other.parts() {
            self.add(fluid, amount);
        }
    }

    /// `total` of the same mixture.
    pub fn scaled(&self, total: Amount) -> Self {
        let of = i128::from(self.total().0);
        let mut scaled = Self::default();
        if of <= 0 {
            return scaled;
        }
        let (mut before, mut given) = (0i128, 0i64);
        for (fluid, amount) in self.parts() {
            before += i128::from(amount.0);
            // What all parts up to this one come to: they add up exactly.
            let up_to = (i128::from(total.0) * before / of) as i64;
            scaled.add(fluid, Amount(up_to - given));
            given = up_to;
        }
        scaled
    }

    /// Takes `amount`, or everything when there is less, with each fluid in
    /// proportion. The parts add up to what was taken exactly.
    pub fn take(&mut self, amount: Amount) -> Self {
        let mut left = self.total().0;
        let mut want = amount.0.clamp(0, left.max(0));
        let mut taken = Self::default();
        for (fluid, held) in self.0.clone() {
            // What is left to take never exceeds what is left to take it from,
            // so no fluid gives more than it has (see `mix::split`).
            let part = crate::mix::split(want, held.0, left);
            taken.add(fluid, Amount(part));
            self.add(fluid, Amount(-part));
            want -= part;
            left -= held.0;
        }
        taken
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taking_keeps_the_proportion_and_the_total() {
        let (water, oil) = (FluidId(0), FluidId(3));
        let mut mix = Contents::of(oil, Amount(100));
        mix.add(water, Amount(301));
        let before = mix.clone();
        let taken = mix.take(Amount(200));
        assert_eq!(taken.total(), Amount(200));
        assert_eq!(taken.amount(oil).0, 50);
        let mut back = mix;
        back.add_all(&taken);
        assert_eq!(back, before);
    }

    #[test]
    fn taking_more_than_there_is_empties_it() {
        let mut mix = Contents::of(FluidId(1), Amount(7));
        mix.add(FluidId(2), Amount(1));
        assert_eq!(mix.take(Amount(1000)).total(), Amount(8));
        assert!(mix.is_empty());
    }
}
