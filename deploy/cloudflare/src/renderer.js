// The version of the code that draws tiles, by kind of slide. It is part of
// where a tile is stored, so raising one makes the next warm-up redo that
// kind's slides and leaves the others alone. Raise the number in the same
// commit as a change to how tiles look, and deploy the tile server with it.
// Until a slide is redone the site shows its old tiles; the daily clean-up
// (cleanup.js) deletes an old pack once the new one is there.
//
// Kinds: DICOM folders and single files (TIFF, SVS), each as a plain picture
// or with channels.
export const RENDERER = {
  file: 1,
  "file-channels": 1,
  dicom: 1,
  "dicom-channels": 1,
};

/** The kind of slide at `uri`; `channels` says whether its tiles are per
 * channel. */
export const kind = (uri, channels) => (uri?.endsWith("/") ? "dicom" : "file") + (channels ? "-channels" : "");

/** Where single tiles of `version` are: version 1 predates the number. */
export const tilePrefix = (version) => (version === 1 ? "tiles/" : `tiles-r${version}/`);

/** The versions to look for, newest first. */
export const versions = (kind, renderer = RENDERER) => Array.from({ length: renderer[kind] }, (_, i) => renderer[kind] - i);
