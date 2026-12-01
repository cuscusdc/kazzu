# Muzo Data synthetic fixture

`muzo-authorized.flac` is a locally generated synthetic FLAC fixture used by
`MuzoDataProvider`'s deterministic loopback E2E test. It contains no service
response, API key, copyrighted recording, or real CDN media. The test server
mimics the documented JSON resolver fields (`id`, `format`, `url`, `quality`),
Bearer authorization, `audio/flac`, and a bounded `206 Content-Range` response;
the fixture validates search → exact-ID authorization → resolve → FLAC decode
through EOF without contacting Muzo Data.
