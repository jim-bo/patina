#!/bin/zsh
# Command-line checks: `patina catalog` and `patina phi`. Run after setup.sh,
# from a normal terminal. Output: $OUT/logs/cli.log
cd "${0:A:h}/../.."
ROOT=$PWD
OUT=${OUT:-test-data/overnight}
P=$ROOT/target/release/patina
export PATINA_CONFIG_DIR=$ROOT/$OUT/config PATINA_DATA_DIR=$ROOT/$OUT/data
C=test-data/corpus
exec > >(tee $OUT/logs/cli.log) 2>&1

echo "### catalog list / search / show (N1: column alignment, N3: sizes)"
$P catalog list
$P catalog search breast has:region-annotations licence:open --facets
$P catalog show tcga-chol

echo "### resolve every dataset"
for id in camelyon16 cmb-pca cptac-coad cptac-ov orion-crc tcga-chol tcga-dlbc tcga-uvm; do
  $P catalog resolve $id -o $OUT/locks/$id.lock.tsv; echo "exit $?"
done
echo "### drift check, croissant, health check"
$P catalog resolve camelyon16 -o $OUT/locks/camelyon16-b.lock.tsv --against $OUT/locks/camelyon16.lock.tsv
$P catalog croissant camelyon16 --lock $OUT/locks/camelyon16.lock.tsv -o $OUT/locks/camelyon16.croissant.json
$P catalog check tcga-chol --locks $OUT/locks/check --probes 2 --report $OUT/locks/check-report.md; echo "exit $?"
echo "### re-fetch skips; unknown key and id"
$P catalog fetch $OUT/locks/tcga-chol.lock.tsv TCGA-W5-AA34-11A-01-TSA --to $OUT/public/tcga
$P catalog fetch $OUT/locks/tcga-chol.lock.tsv NOPE --to $OUT/public/tcga; echo "exit $?"
$P catalog show nope; echo "exit $?"

echo "### phi check without and with OCR (N4-N7, bug 38)"
$P phi check --no-ocr --overview $C/large-aperio-cmu1/CMU-1.svs $C/large-hamamatsu-os2/OS-2.ndpi \
  $C/large-ome-tiff-leica2/Leica-2.ome.tiff $C/large-dicom-jp2k/DCM_0.dcm \
  "$C/large-hamamatsu-vms/CMU-1-40x - 2010-01-12 13.24.05.vms" $C/large-cycif-002-cycle-01/exemplar-002-cycle-01.ome.tiff
echo "exit $?"
$P phi check --out $OUT/phi-out $C/large-aperio-cmu1/CMU-1.svs $C/large-hamamatsu-os2/OS-2.ndpi $OUT/public/tcga/*.svs
echo "exit $?"
$P phi images --out $OUT/phi-images $C/large-aperio-cmu1/CMU-1.svs
$P phi inventory $C/large-aperio-cmu1/CMU-1.svs | head -30
echo "### phi check on a missing file and on a non-slide"
$P phi check /nope.svs; echo "exit $?"
$P phi check e2e/overnight/README.md; echo "exit $?"
echo CLI_DONE
