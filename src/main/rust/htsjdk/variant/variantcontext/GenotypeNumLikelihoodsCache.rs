//! Hybrid cache for the number of genotype likelihoods at a given ploidy.
#![allow(non_snake_case)]
use super::{GenotypeLikelihoods, GenotypeLikelihoodsError as Error};
use std::{collections::HashMap, sync::Mutex};

#[derive(Debug)]
pub struct GenotypeNumLikelihoodsCache {
    table: Vec<Vec<i32>>,
    dynamic: Mutex<HashMap<(i32, i32), i32>>,
}
impl GenotypeNumLikelihoodsCache {
    pub fn new() -> Self {
        Self::withDimensions(5, 10).expect("default likelihood counts fit in i32")
    }
    pub(crate) fn withDimensions(numAlleles: i32, ploidy: i32) -> Result<Self, Error> {
        for n in [numAlleles, ploidy] {
            if n < 0 {
                return Err(Error::NegativeArraySize(n.to_string()));
            }
        }
        let mut table = Vec::new();
        if ploidy != 0 {
            for a in 1..=numAlleles {
                let row = (1..=ploidy)
                    .map(|p| GenotypeLikelihoods::calcNumLikelihoods(a, p))
                    .collect::<Result<_, _>>()?;
                table.push(row);
            }
        }
        Ok(Self {
            table,
            dynamic: Mutex::new(HashMap::new()),
        })
    }
    pub fn get(&self, numAlleles: i32, ploidy: i32) -> Result<i32, Error> {
        if numAlleles <= 0 || ploidy <= 0 {
            return Err(Error::IllegalArgument(format!("numAlleles and ploidy must both exceed 0, but they are numAlleles: {numAlleles}, ploidy: {ploidy}")));
        }
        // Keep HTSJDK's strict bounds for the static part of the cache.
        if (numAlleles as usize) < self.table.len()
            && (ploidy as usize) < self.table[numAlleles as usize].len()
        {
            return Ok(self.table[numAlleles as usize - 1][ploidy as usize - 1]);
        }
        let mut cache = self.dynamic.lock().unwrap_or_else(|e| e.into_inner());
        let key = (numAlleles, ploidy);
        if let Some(&value) = cache.get(&key) {
            return Ok(value);
        }
        let value = GenotypeLikelihoods::calcNumLikelihoods(numAlleles, ploidy)?;
        cache.insert(key, value);
        Ok(value)
    }
}
impl Default for GenotypeNumLikelihoodsCache {
    fn default() -> Self {
        Self::new()
    }
}
