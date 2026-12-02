# On-chain xpub setup

Projects can take on-chain payments to their own wallet from an extended public key. The feature is off until you set `GATEWAY_BITCOIN_NETWORK`. See the customer side in [On-chain from your own xpub](/guide/onchain-xpub).

| Variable | Default | Meaning |
| --- | --- | --- |
| `GATEWAY_BITCOIN_NETWORK` | unset | `mainnet`, `testnet`, `signet` or `regtest`. Turns on xpub providers and fixes the network every key must match. |
| `GATEWAY_ESPLORA_URL` | mempool.space for the network | The Esplora API the gateway polls. Required on regtest unless you use bitcoind. Must be an http or https URL. |
| `GATEWAY_XPUB_BITCOIND_URL`, `GATEWAY_XPUB_BITCOIND_USER`, `GATEWAY_XPUB_BITCOIND_PASS` | unset | A bitcoind RPC the gateway may use for providers whose source is `bitcoind`. All three are needed together. |
| `GATEWAY_XPUB_POLL_SECS` | `20` | How often the chain is polled. |
| `GATEWAY_XPUB_GRACE_HOURS` | `48` | How long an unpaid address is watched after its attempt expired. |

## Esplora or bitcoind

The default source is Esplora. It needs no node of your own, but the Esplora server sees every address the gateway asks about. Point `GATEWAY_ESPLORA_URL` at your own instance if that matters.

With bitcoind the gateway creates a watch-only wallet per provider and imports the descriptor with `importdescriptors`. Only set the bitcoind variables for a node you trust with that. A provider asks for it with `source` set to `bitcoind` in its config, and is refused when the gateway has no bitcoind configured. The other choice is `esplora`.

A provider may carry its own `esplora_url`. On an operator trusted project any http or https URL is accepted. On an untrusted project the URL must be https and must resolve to a public address, the same rule as webhook URLs, so a customer cannot make the gateway call your internal network.

## Checks

- The key is rejected when it does not match `GATEWAY_BITCOIN_NETWORK`. A wrong network is the usual cause of a refused provider.
- The provider detail in the console shows the chain source and whether it is healthy. A failing source counts against the provider like any other failure and switches it off after repeated errors.
- Refunds from these providers are manual, so tell support to expect that.
