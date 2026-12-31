// What Benchmarks shows. results.json is made by evidence/build.py, which
// checks its numbers; pictures.json has the outlines drawn on the pictures.
import results from "./results.json";
export { results };

const files = import.meta.glob("./img/*.jpg", { eager: true, query: "?url", import: "default" });
export const picture = (name) => files[`./img/${name}`];

/// The marks: how strong the evidence is, never how good the method is.
export const MARKS = {
  tested: { word: "Tested", colour: "#8fe3cb", fill: "M7 3a4 4 0 1 0 .01 0Z", say: "People or a laboratory gave the right answer, on many images" },
  tried: { word: "Tried", colour: "#edbb80", fill: "M7 3a4 4 0 0 0 0 8Z", say: "A few images, or faults that we made ourselves" },
  same: { word: "Checked against the original only", colour: "#a9c8ff", fill: "", say: "It gives the same numbers as the program it comes from, or as other programs. Whether they are right on your images is another question" },
  gap: { word: "Not tested", colour: "#a5adb6", fill: "", dash: "2.2 2.2", say: "Nobody has checked it with a known answer" },
  none: { word: "No method yet", colour: "#a5adb6", line: true },
};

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
