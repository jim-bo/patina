// A made-up DICOM slice of 2 rows and 3 columns, or `rows` by `columns`, for tests.
const LONG = ["OW", "SQ"];

export function dicom({ syntax = "1.2.840.10008.1.2.1", modality = "CT", values, rows = 2, columns = 3, window = [40, 400], z = 7 }) {
  const explicit = syntax !== "1.2.840.10008.1.2";
  const little = syntax !== "1.2.840.10008.1.2.2";
  const u16 = (n, le = little) => { const b = Buffer.alloc(2); b[le ? "writeUInt16LE" : "writeUInt16BE"](n); return b; };
  const u32 = (n, le = little) => { const b = Buffer.alloc(4); b[le ? "writeUInt32LE" : "writeUInt32BE"](n); return b; };
  const element = (tag, vr, value, { n, le = little, ex = explicit } = {}) => {
    let v = Buffer.isBuffer(value) ? value : Buffer.from(value);
    if (v.length % 2) v = Buffer.concat([v, Buffer.from(" ")]);
    const size = n ?? v.length;
    const head = [u16(tag >>> 16, le), u16(tag & 0xffff, le)];
    if (!ex || tag >>> 16 === 0xfffe) head.push(u32(size, le));
    else if (LONG.includes(vr)) head.push(Buffer.from(vr), Buffer.alloc(2), u32(size, le));
    else head.push(Buffer.from(vr), u16(size, le));
    return Buffer.concat([...head, v]);
  };
  const open = 0xffffffff;
  // A sequence and an item of unknown length, with an image size inside that
  // is not the slice's.
  const inside = element(0xfffee000, "", Buffer.concat([element(0x00280010, "US", u16(99)), element(0xfffee00d, "", "")]), { n: open });
  const uid = (tag, value) => element(tag, "UI", value.length % 2 ? `${value}\0` : value, { le: true, ex: true });
  const meta = Buffer.concat([uid(0x00020002, "1.2.840.10008.5.1.4.1.1.2"), uid(0x00020003, "1.2.3"), uid(0x00020010, syntax), uid(0x00020012, "1.2.3")]);
  return Buffer.concat([
    Buffer.alloc(128), Buffer.from("DICM"),
    element(0x00020000, "UL", u32(meta.length, true), { le: true, ex: true }), meta,
    element(0x00080060, "CS", modality),
    element(0x00081140, "SQ", Buffer.concat([inside, element(0xfffee0dd, "", "")]), { n: open }),
    element(0x00200032, "DS", `0\\0\\${z}`),
    element(0x00200037, "DS", "1\\0\\0\\0\\1\\0"),
    element(0x00280002, "US", u16(1)),
    element(0x00280004, "CS", "MONOCHROME2"),
    element(0x00280010, "US", u16(rows)), element(0x00280011, "US", u16(columns)),
    element(0x00280030, "DS", "1\\1"),
    element(0x00280100, "US", u16(16)), element(0x00280101, "US", u16(12)), element(0x00280102, "US", u16(11)), element(0x00280103, "US", u16(0)),
    ...(window ? [element(0x00281050, "DS", `${window[0]}`), element(0x00281051, "DS", `${window[1]}`)] : []),
    element(0x00281052, "DS", modality === "CT" ? "-1000" : "0"), element(0x00281053, "DS", "1"),
    element(0x7fe00010, "OW", Buffer.concat(values.map((x) => u16(modality === "CT" ? x + 1000 : x)))),
  ]);
}
