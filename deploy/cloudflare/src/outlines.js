// The outlines a dataset's publisher drew on its slides, for catalog slides
// (docs/view-only.md, "The catalog"). Nothing is stored: the published file
// is read from the dataset's public bucket when a slide is opened, and
// turned into the features the Patina apps make of it. Keep it the same as
// `Layer::features` and `read_asap` in crates/patina-catalog/src/layers.rs;
// test/fixtures/outlines.json holds both to one answer.
//
// `layer` comes from scripts/catalog.py: what every feature of the layer
// carries, and per published class its name, colour and label record.

/** The largest file read, over twice the largest there is. */
export const MAX_XML = 10e6;

const ENTITIES = { amp: "&", lt: "<", gt: ">", quot: '"', apos: "'" };
const text = (s) => s.replace(/&(#x[0-9a-f]+|#\d+|\w+);/gi, (all, e) => {
  if (e[0] !== "#") return ENTITIES[e] ?? all;
  return String.fromCodePoint(e[1].toLowerCase() === "x" ? parseInt(e.slice(2), 16) : Number(e.slice(1)));
});
const attribute = (tag, name) => {
  const m = tag.match(new RegExp(`\\s${name}\\s*=\\s*(?:"([^"]*)"|'([^']*)')`));
  return m ? text(m[1] ?? m[2]) : null;
};

/** ASAP XML as `[{ name, group, geometry }]`, in level-0 pixels. */
export function readAsap(xml) {
  if (!/<ASAP_Annotations[\s>]/.test(xml)) throw new Error("not ASAP XML");
  const out = [];
  for (const [, tag, body] of xml.matchAll(/<Annotation(\s[^>]*[^/>]|)>(.*?)<\/Annotation>/gs)) {
    const points = [];
    for (const [c] of body.matchAll(/<Coordinate\s[^>]*>/g)) {
      const x = attribute(c, "X");
      const y = attribute(c, "Y");
      const at = [Number(x), Number(y)];
      if (!x || !y || !at.every(Number.isFinite)) throw new Error("a coordinate is not a number");
      const order = attribute(c, "Order");
      points.push({ order: /^\d+$/.test(order ?? "") ? Number(order) : points.length, at });
    }
    if (!points.length) continue;
    const ring = points.sort((a, b) => a.order - b.order).map((p) => p.at);
    const type = attribute(tag, "Type") ?? "Polygon";
    let geometry;
    if (type === "Dot") geometry = { type: "Point", coordinates: ring[0] };
    else if (type === "PointSet") geometry = { type: "MultiPoint", coordinates: ring };
    else {
      if (ring.length < 3) continue;
      const [first, last] = [ring[0], ring.at(-1)];
      if (first[0] !== last[0] || first[1] !== last[1]) ring.push(first);
      geometry = { type: "Polygon", coordinates: [ring] };
    }
    const group = attribute(tag, "PartOfGroup");
    out.push({ name: attribute(tag, "Name"), group: group && group !== "None" ? group : null, geometry });
  }
  return out;
}

/** A layer file as a GeoJSON FeatureCollection. */
export function features(layer, slide, xml) {
  const seen = {};
  return {
    type: "FeatureCollection",
    features: readAsap(xml).map(({ name, group, geometry }, i) => {
      const known = group === null ? null : layer.classes[group];
      const label = known?.name ?? group;
      const properties = {
        ...layer.properties,
        patina: { ...layer.properties.patina, description: `${layer.properties.patina.description}, slide ${slide}` },
      };
      // ASAP numbers its shapes; number them per class instead.
      // Single cells get none, which would cover the slide with names.
      const generic = name === null || /^Annotation \d*$/.test(name);
      if (!label || !generic) {
        if (name !== null) properties.name = name;
      } else if (!known?.cell) properties.name = `${label} ${(seen[label] = (seen[label] ?? 0) + 1)}`;
      if (label) properties.classification = { name: label, color: known?.color ?? [255, 200, 0] };
      if (group) properties.catalogLabel = known?.stamp ?? { published: group };
      return { type: "Feature", id: `${layer.prefix}-${i}`, geometry, properties };
    }),
  };
}

/** The outlines of a catalog slide, or null when they cannot be read now. */
export async function outlines(layer, slide, get = fetch) {
  try {
    const res = await get(slide.outlines, { cf: { cacheEverything: true, cacheTtl: 86400 * 30 }, signal: AbortSignal.timeout(15_000) });
    if (!res.ok || Number(res.headers.get("content-length") ?? 0) > MAX_XML) {
      await res.body?.cancel();
      throw new Error(`${res.status}, ${res.headers.get("content-length")} bytes`);
    }
    return features(layer, slide.name, await res.text());
  } catch (e) {
    console.error(`outlines ${slide.outlines}: ${e.message}`);
    return null;
  }
}
