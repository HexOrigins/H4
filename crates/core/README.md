# core

Shared domain value types without product policy or infrastructure dependencies.
`Product` accepts the legacy API values `BHIVE` and `RECON`. `ProviderKey`
pairs a product with an identifier of 1 to 128 ASCII letters, digits, dots,
underscores, colons, or hyphens. Its debug output redacts the identifier.
These values do not authenticate a product or provider. Callers must obtain
identity from authenticated server context.
