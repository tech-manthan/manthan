# Kotlin types for the Manthan agent app-server

`src/main/kotlin/dev/manthan/agent/Generated.kt` holds the protocol's types as
`kotlinx.serialization` classes (sealed interfaces for tagged unions, discriminator `type`),
written by `just app-server-schema` from `sdk/agent/schema/app-server.v1.json`. Do not edit it.

It needs `org.jetbrains.kotlinx:kotlinx-serialization-json` (Apache-2.0) and the
serialization compiler plugin. Use a `Json { ignoreUnknownKeys = true }` instance so fields
added in later minor versions are skipped. There is no client class yet: the JetBrains plugin
will build one on these types. Not published.
