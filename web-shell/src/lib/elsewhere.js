// Datasets of the catalog whose slides don't open on this site: what they
// need, and why, in words (deploy/cloudflare/scripts/catalog.py, `away`).

export const HERE = "Opens here";
export const NEEDS = { download: "Download required", app: "Desktop app only" };

const WHY = {
  zip: "They are published inside large zip files, which a browser can't open slide by slide.",
  aspera: "The Cancer Imaging Archive sends them only by IBM Aspera, a way of sending files that browsers don't have.",
  xenium: "A Xenium run has to be downloaded whole before it opens.",
  "visium-hd": "A Visium HD run has to be downloaded whole before it opens.",
  archive: "The archive that keeps them is not made for reading slides piece by piece from a public website.",
  "non-commercial": "The licence is for non-commercial use only. This site shows only what is free for any use, with credit.",
  "no-licence": "The publisher states no licence, so this site does not show them.",
  licence: "The licence does not let this site show them.",
};

export const reasons = (d) => d.why.map((w) => WHY[w]).filter(Boolean);

/// 517445102994 as "517 GB".
export function size(bytes) {
  const [n, unit] = bytes >= 1e12 ? [bytes / 1e12, "TB"] : bytes >= 1e9 ? [bytes / 1e9, "GB"] : [bytes / 1e6, "MB"];
  return `${n < 10 ? Math.round(n * 10) / 10 : Math.round(n)} ${unit}`;
}
