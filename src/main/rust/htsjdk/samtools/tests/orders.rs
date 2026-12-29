//! Sorts whose comparisons contradict each other. The expected values are hashes of the answers of
//! HTSJDK 5.0.0 on a Java 17 machine to the same input.
use crate::htsjdk::{
    samtools::{
        cram::encoding::core::huffmanUtils::HuffmanParamsCalculator, BAMIndexMerger, Bin,
        BinningIndexContentBinList, Chunk,
    },
    tribble::index::{
        interval::{Interval, IntervalChrIndex},
        Block, ChrIndex,
    },
};

const SIZES: [usize; 5] = [5, 33, 100, 300, 700];

struct Numbers(i32);
impl Numbers {
    fn next(&mut self, limit: usize) -> i64 {
        self.0 = self.0.wrapping_mul(1_103_515_245).wrapping_add(12345);
        i64::from(self.0 as u32 >> 16) % limit as i64
    }
}
fn hash(values: impl IntoIterator<Item = i64>) -> i32 {
    values.into_iter().fold(0, |hash: i32, value| {
        hash.wrapping_mul(31)
            .wrapping_add((value ^ (value as u64 >> 32) as i64) as i32)
    })
}

/// The comparator of the blocks calls the first one of two equal starts the smaller one, starts
/// that differ by one are equal for it, the offsets of merged chunks lie more than 2^63 apart, and
/// the frequencies of the symbols add up to more than 2^31.
#[test]
fn contradictory_sorts_have_the_order_of_java() {
    let mut numbers = Numbers(1);
    for (close, expected) in [
        (
            true,
            [200373, -1839368777, 1867773429, -832157533, 1241884072],
        ),
        (
            false,
            [458068, 182978278, 1467705729, -510779511, -937835691],
        ),
    ] {
        let hashes = SIZES.map(|size| {
            let mut index = IntervalChrIndex::withName("c");
            for _ in 0..size {
                let start = 1 + numbers.next(500) as i32;
                let end = start + numbers.next(60) as i32;
                let place = numbers.next(1 + size / 4);
                let position = if close {
                    place * 5000 + numbers.next(2)
                } else {
                    numbers.next(3 * size) * 1001
                };
                index.insert(Interval::withBlock(start, end, Block::new(position, 10)));
            }
            let blocks = index.getBlocks(1, 600).unwrap();
            hash(
                blocks
                    .iter()
                    .flat_map(|b| [b.getStartPosition(), b.getEndPosition()]),
            )
        });
        assert_eq!(hashes, expected);
    }
    let hashes = SIZES.map(|size| {
        let chunk = |_| {
            let start = (numbers.next(65536) << 48) + (numbers.next(65536) << 20);
            Chunk::new(start, start + 1)
        };
        let mut bin = Bin::new(0, 0);
        bin.setChunkList(Some((0..size).map(chunk).collect()));
        let bins = BinningIndexContentBinList::new(vec![Some(bin)], 1);
        let merged = BAMIndexMerger::mergeBins(&[Some(&bins)], &[0]).unwrap();
        let bin = merged.getBin(0).unwrap().unwrap();
        hash(bin.getChunkList().iter().map(Chunk::getChunkStart))
    });
    assert_eq!(
        hashes,
        [-863221291, -2025260066, 1122403864, -1605806507, 367351139]
    );
    let hashes = [5, 20, 33, 40, 50, 64].map(|size| {
        let mut symbols = HuffmanParamsCalculator::new();
        for symbol in 0..size {
            let count = 1 + (numbers.next(32768) << 16) as i32;
            symbols.addSymbolObservations(symbol, count).unwrap();
        }
        let params = symbols.getHuffmanParams().unwrap();
        hash(params.getCodeWordLengths().iter().copied().map(i64::from))
    });
    assert_eq!(
        hashes,
        [2893604, 506947812, 426944654, -764858621, 1828531713, 723751516]
    );
}
