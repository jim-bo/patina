// Which scans of a patient belong to one examination, by what their files
// say: one study, or one frame of reference (positions that can be compared,
// as a PET/CT's are even where its CT and PET are kept as two studies).
import { firstHead } from "./scanpicture.js";

const heads = new Map();
/// What a scan's files say of its examination: { study, frame, normal }, or
/// null where they can't be read. Asked once for each scan.
export function examOf(scan) {
  // A study in the project's archive is its own answer.
  if (scan.key.startsWith("study:")) return Promise.resolve({ study: scan.key.slice(6) });
  if (!heads.has(scan.key)) heads.set(scan.key, firstHead(scan.key).then(told).catch(() => (heads.delete(scan.key), null)));
  return heads.get(scan.key);
}

function told(h) {
  if (!h) return null;
  const o = h.orientation;
  const normal = o?.length === 6 ? [o[1] * o[5] - o[2] * o[4], o[2] * o[3] - o[0] * o[5], o[0] * o[4] - o[1] * o[3]] : null;
  return { study: h.study, frame: h.frame, normal };
}

const oneFrame = (a, b) => !!a?.frame && a.frame === b?.frame;
/// Whether two scans are known to be of one examination. False says only
/// that their files don't show it.
export const sameExam = (a, b) => (!!a?.study && a.study === b?.study) || oneFrame(a, b);
/// Whether a slice's location in one is the same place in the other.
export const sameLevels = (a, b) => oneFrame(a, b) && !!a.normal && !!b.normal && a.normal.reduce((n, x, i) => n + x * b.normal[i], 0) > 0.999;
