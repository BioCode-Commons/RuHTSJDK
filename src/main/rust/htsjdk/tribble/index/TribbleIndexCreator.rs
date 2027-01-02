/*
 * The MIT License
 *
 * Copyright (c) 2014 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
 * THE SOFTWARE.
 */

//! Metadata shared by creators of Tribble indexes. Replacing a property
//! leaves it at the same insertion position in the serialized header.
#![allow(non_snake_case)]
use crate::htsjdk::samtools::SAMSequenceDictionary;
use std::collections::HashMap;

#[derive(Clone, Debug, Default)]
pub struct TribbleIndexCreator {
    properties: Vec<(String, String)>,
    lookup: HashMap<String, usize>,
}

impl TribbleIndexCreator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn addProperty(&mut self, key: &str, value: &str) {
        if let Some(&index) = self.lookup.get(key) {
            let prior = &mut self.properties[index].1;
            prior.clear();
            prior.push_str(value);
        } else {
            self.lookup.insert(key.to_owned(), self.properties.len());
            self.properties.push((key.to_owned(), value.to_owned()));
        }
    }

    pub fn setIndexSequenceDictionary(&mut self, dict: &SAMSequenceDictionary) {
        for sequence in dict.getSequences() {
            let name = sequence.getSequenceName().unwrap_or("null");
            self.addProperty(
                &format!("DICT:{name}"),
                &sequence.getSequenceLength().to_string(),
            );
        }
    }

    pub(crate) fn getProperties(&self) -> &[(String, String)] {
        &self.properties
    }
}
