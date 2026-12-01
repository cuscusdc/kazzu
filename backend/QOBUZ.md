# Qobuz catalogue provider

`QobuzProvider` is an opt-in adapter for the official Qobuz catalogue API. The
integrator must obtain an App ID from Qobuz's partner/advertiser program and
supply it to `QobuzProvider::new(app_id)`. The adapter sends it as `X-App-Id`
for each request. It does not have a built-in ID, place the ID in URLs, or
implement Qobuz audio playback. It exposes text search for tracks, albums and
artists, plus `track_metadata` lookup for a Qobuz track's numeric internal ID.

The provider requires authentication and reports `streaming: false`. It is not
registered in a default registry; callers explicitly construct and register it.
Qobuz album IDs are treated as opaque strings (including alphanumeric IDs and
leading zeros); track and artist IDs are numeric. When Qobuz supplies a track
version separately, the adapter includes it in the returned title so live,
remastered and studio versions are less likely to be grouped together. A track
ID lookup verifies that Qobuz returned the requested ID. Requests do not follow
redirects, preventing the custom App ID header from being forwarded.

Qobuz catalog search is limited to 50 results per entity and uses 5 second
connect and 15 second total HTTP timeouts. Qobuz can reject test or unauthorized
App IDs. HTTP 401/403 are classified as authentication errors; HTTP 400 is
classified as an App ID error only when Qobuz's response explicitly mentions
`app_id`/application ID. Other 400 responses remain request errors. HTTP 429 is
reported as rate limited.

A deterministic loopback test exercises `ProviderRegistry`, query encoding,
`X-App-Id`, the catalog response shape, internal track-ID lookup, and rejection
of invalid IDs. To run the live contract check after receiving a valid ID, use:

```sh
QOBUZ_APP_ID='<issued App ID>' cargo test --manifest-path backend/Cargo.toml --test qobuz_live -- --ignored
```

No successful authenticated live check has been performed yet. A simulated App ID previously returned a credential error, so live validation
remains pending an App ID issued to Kazzu.

References: [Qobuz partner and advertiser information](https://www.qobuz.com/gb-en/page/annonceurs-partenariats) and the [LMS Community Qobuz API consumer](https://github.com/LMS-Community/plugin-Qobuz/blob/master/API.pm), whose HTTP client sends `X-App-Id` and whose catalogue calls use `catalog/search` with `query` and `type` parameters.
