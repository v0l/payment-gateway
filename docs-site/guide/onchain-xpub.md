# On-chain from your own xpub

With this method the money goes to a wallet you control and the gateway holds no keys. You give it an extended public key or an output descriptor. It derives a fresh address for every attempt, watches those addresses and marks the payment paid when the deposit confirms. It can never spend the funds.

The operator of the gateway must have turned the feature on first. If the method is missing from the list when you add a provider, see [On-chain xpub setup](/operator/onchain-xpub).

## Add the method

In the console, go to Developers, Payment methods and add "Bitcoin on-chain (your xpub)". Through the API the method is `onchain` and the provider type is `xpub`. Paste one of these:

- An extended public key. The prefix picks the script type: `xpub` for legacy pkh, `ypub` for sh(wpkh) and `zpub` for native segwit wpkh.
- An output descriptor: `pkh`, `sh(wpkh)`, `wpkh`, or a key only `tr` for taproot. A checksum is optional, but if you include one it must be valid.

The key must belong to the network the gateway runs on. A mainnet key is refused on a testnet or regtest gateway, and the other way round.

## Check the first three addresses

When you save the provider the response carries `preview_addresses`, the first three addresses the gateway will hand out. Open the same account in your wallet and compare them before you take a real payment. If they differ, you pasted the wrong account or the wrong script type. Delete the provider and add it again.

## How addresses are used

- Every attempt gets the next address on the external chain, the path `/0/i`. The index is stored per provider, goes up atomically and is never reused, so two customers never see the same address.
- An unpaid address is watched until its attempt expires plus a grace period, 48 hours unless the operator changed `GATEWAY_XPUB_GRACE_HOURS`. Funds sent in that window still count. Funds sent later still arrive in your wallet, but the gateway no longer links them to the payment.
- Your wallet needs to look ahead far enough to see the addresses the gateway issued. If you pay out many attempts that nobody paid, raise the gap limit in your wallet, or the later deposits will not show there.
- The provider detail page shows the script, the next index, the addresses issued and whether the chain source is healthy. Use **Rescan** with a start index and a count to re-check a range of issued addresses.

## Confirmations

Set the number of confirmations a deposit needs before the payment counts as paid, from 0 to 100. The default is 1. With 0 the payment is paid as soon as the transaction is in a block, never on an unconfirmed one. Underpayment, overpayment and late payment rules are the same as for the LND on-chain method, and the pay page shows "0 of N" while it waits. An `attempt.received` webhook fires when a deposit is first seen. See [Webhooks](/guide/webhooks).

## Refunds are manual

The gateway cannot send money, so it cannot refund from this method. A refund is recorded as completed with `external_id` set to `manual` and `manual` true on the refund object. Send the money from your own wallet to the customer's address.

## Privacy

The gateway, and the Esplora server it asks, learn every address you receive on through this key and can link them to each other. Use an account you are happy to have linked, not your main wallet.

See also [Payment methods](/guide/payment-methods).
