#!/bin/zsh
# Fetch and lay out the public test data for the overnight test pass.
# Run from the repository root, in a normal terminal (not a sandbox: a
# filtering proxy breaks TLS for patina's own downloads and makes
# fetch-corpus.py report checksum mismatches).
#
#   zsh e2e/overnight/setup.sh            # everything except the 48 GB Zarr
#   BIG_ZARR=1 zsh e2e/overnight/setup.sh # also the 50-channel Zarr
#
# Everything goes under test-data/ (git-ignored). About 6 GB in all.
set -u
cd "${0:A:h}/../.."
ROOT=$PWD
OUT=${OUT:-test-data/overnight}
P=$ROOT/target/release/patina
export PATINA_CONFIG_DIR=$ROOT/$OUT/config PATINA_DATA_DIR=$ROOT/$OUT/data

mkdir -p $OUT/{shots,logs,config,data,locks/check,public/tcga,public/camelyon,phi-out,phi-images,bulk/sub,server,server-slides}

echo "== build"
cargo build --release -p patina-app --bin patina || exit 1

echo "== 1. OpenSlide, OME and MCMICRO sample slides (core + extended tiers, ~1 GB)"
python3 scripts/fetch-corpus.py --tier extended
echo "== 2. large tier we use (CMU-1 SVS, OS-2 NDPI, VMS, DICOM JP2K, Leica-2, CyCIF cycles; ~3.5 GB)"
python3 scripts/fetch-corpus.py --tier large --only large-aperio-cmu1 large-hamamatsu-os2 \
  large-hamamatsu-vms large-dicom-jp2k large-ome-tiff-leica2 large-cycif-001-cycle-07 \
  large-cycif-001-cycle-08 large-cycif-002-cycle-01

echo "== 3. Orion CRC01 registration pairs (needs numpy scipy tifffile imagecodecs fsspec aiohttp)"
if [[ ! -f test-data/registration/pairs.json ]]; then
  [[ -d .venv ]] || { python3 -m venv .venv && .venv/bin/pip install numpy scipy tifffile imagecodecs fsspec aiohttp; }
  .venv/bin/python -I scripts/make-registration-pairs.py --out test-data/registration
fi

echo "== 4. catalog locks, two small TCGA-CHOL frozen slides, one CAMELYON16 slide (~1.2 GB)"
for id in camelyon16 tcga-chol; do
  $P catalog resolve $id -o $OUT/locks/$id.lock.tsv
done
$P catalog fetch $OUT/locks/tcga-chol.lock.tsv TCGA-W5-AA34-11A-01-TSA TCGA-W5-AA2Z-11A-01-TSA --to $OUT/public/tcga
$P catalog fetch $OUT/locks/camelyon16.lock.tsv --all --filter test_001 --to $OUT/public/camelyon

echo "== 5. OCR models for the PHI check (~12 MB, into the isolated data folder)"
$P phi models

echo "== 6. a bulk-import folder with good, linked, broken and truncated files"
B=$OUT/bulk
ln -sf $ROOT/test-data/corpus/large-aperio-cmu1/CMU-1.svs $B/CMU-1.svs
ln -sf $ROOT/test-data/corpus/large-hamamatsu-os2/OS-2.ndpi $B/OS-2.ndpi
ln -sf $ROOT/test-data/corpus/large-ome-tiff-leica2/Leica-2.ome.tiff $B/Leica-2.ome.tiff
cp $OUT/public/tcga/*.svs $B/
cp test-data/corpus/aperio-jp2k/JP2K-33003-1.svs $B/sub/
printf 'not a slide' > $B/broken.svs
head -c 200000 $B/TCGA-W5-AA2Z-*.svs > $B/truncated.svs
echo notes > $B/readme.txt

echo "== 7. a slide folder for the test server (symlinks on purpose: finding N50)"
S=$OUT/server-slides
ln -sf $ROOT/test-data/corpus/large-aperio-cmu1/CMU-1.svs $S/CMU-1.svs
ln -sf $ROOT/test-data/corpus/large-hamamatsu-os2/OS-2.ndpi $S/OS-2.ndpi
ln -sf $ROOT/test-data/corpus/large-cycif-001-cycle-07/exemplar-001-cycle-07.ome.tiff $S/exemplar-001-cycle-07.ome.tiff
cp $OUT/public/tcga/*.svs $S/

if [[ ${BIG_ZARR:-0} == 1 && ! -f test-data/big-50ch.ome.zarr/zarr.json ]]; then
  echo "== 8. synthetic 50-channel OME-Zarr (~48 GB on disk)"
  cargo build --release -p patina-slide --example make_big_zarr
  ./target/release/examples/make_big_zarr test-data/big-50ch.ome.zarr
fi
echo SETUP_DONE
