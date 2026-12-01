# Muzo Data synthetic fixture

`muzo-synthetic.flac` is a locally generated synthetic FLAC fixture used by
`MuzoDataProvider`'s deterministic loopback end-to-end test. It contains no
service response, API key, or real CDN media. The test server mimics the
resolver fields (`id`, `format`, `url`, `quality`), Bearer key, `audio/flac`,
and a bounded `206 Content-Range` response. The test maps a YouTube Music
catalogue ID to the source, resolves the FLAC, and decodes it through EOF
without contacting Muzo Data.
