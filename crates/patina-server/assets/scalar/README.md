# Scalar API reference (vendored)

`standalone.js.gz` is `dist/browser/standalone.js` from the npm package
[`@scalar/api-reference`](https://www.npmjs.com/package/@scalar/api-reference)
1.88.1, compressed with `gzip -9`. It is MIT-licensed (see `LICENSE` and
`THIRD_PARTY_NOTICES`). The server serves it at `/api/docs/scalar.js` so the
API reference page works without a CDN.

To update: download the package tarball, then
`gzip -9 -c package/dist/browser/standalone.js > standalone.js.gz`, copy its
`LICENSE` and `THIRD_PARTY_NOTICES`, and change the version here and in
`src/openapi.rs`.
