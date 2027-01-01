// What Benchmarks shows. results.json is made by evidence/build.py, which
// checks its numbers; pictures.json has the outlines drawn on the pictures.
import results from "./results.json";
export { results };

const files = import.meta.glob("./img/*.jpg", { eager: true, query: "?url", import: "default" });
export const picture = (name) => files[`./img/${name}`];

/// The marks: how strong the evidence is, never how good the method is. So one
/// colour for all, and no green, which would read as "passed".
export const MARKS = {
  tested: { word: "Independent test set", fill: "M7 1.4a5.6 5.6 0 1 0 .01 0Z", say: "Scored against a reference standard, on images not used for training or tuning" },
  seen: { word: "Possible training overlap", fill: "M7 3.6a3.4 3.4 0 1 0 .01 0Z", say: "Scored, but the method may have been trained on these images or patients" },
  tried: { word: "Preliminary", fill: "M7 1.4a5.6 5.6 0 0 0 0 11.2Z", say: "Few images, or synthetic test cases only" },
  same: { word: "Software check only", sign: "M3 5h8M3 9h8", say: "Output matches reference software. Accuracy on tissue or patients not evaluated" },
  gap: { word: "Not evaluated", fill: "", say: "No comparison with a reference standard yet" },
  none: { word: "No method yet", sign: "M4 7h6" },
};
/// The signs of the table by organ.
export const SMALL = "△";
// Training overlap: nobody can rule it out, or it is known.
export const OVERLAP = { possible: "†", confirmed: "‡" };

export const METHODS = {
  "stardist-he": { name: "StarDist", colour: "#ff9a4d", shape: "M0 -6.5L6.5 5.5L-6.5 5.5Z" },
  "kongnet-he": { name: "KongNet", colour: "#4fd1a5", shape: "M-5.5 -5.5H5.5V5.5H-5.5Z" },
  "cellpose-sam": { name: "Cellpose-SAM", colour: "#79b8ff", shape: "M-6 0a6 6 0 1 0 12 0a6 6 0 1 0 -12 0Z" },
};

/// The lowest and highest of the methods' scores: "0.76 to 0.83".
export function range(values) {
  const [low, high] = [Math.min(...values), Math.max(...values)].map((v) => v.toFixed(2));
  return low === high ? low : `${low} to ${high}`;
}
