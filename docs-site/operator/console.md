# Console tools

Operators see an extra Operator menu in the console top bar. These pages and endpoints need an operator account with two factor authentication (or `GATEWAY_OPERATOR_2FA_GRACE=1` while bootstrapping).

## Projects

The Projects page lists every project with its status (test, live or disabled), payment count, paid volume over 30 days, the daily payment limit and the time of the last payment. Use it to spot idle or noisy projects. The same data is at `GET /console/api/operator/tenants`.

## Support view

Open a project from the list with "support view" for a read only look at its dashboard numbers, recent payments, providers and webhook endpoint health. No secrets are shown and nothing can be changed from this page. Every open is written to the audit log as `support.viewed` with the project id, so ask the customer first.

## Global search

Paste a payment id (or its first characters), a reference, an invoice hash or a transaction id into the search box. Each hit shows the project, the payment and which field matched, and opens the payment detail. Search needs at least 4 characters. Endpoint: `GET /console/api/operator/search?q=`.

## Platform health

`GET /console/api/operator/health` and the cards at the top of the Projects page show the number of projects, disabled projects, pending payments, webhooks waiting, abandoned webhooks in the last 24 hours and uptime. It is a quick check before looking at metrics, see [Monitoring and alerts](/operator/monitoring).

## Terms acceptance

Set `GATEWAY_TERMS_VERSION` to a short label such as `2027-01` to record who agreed to the terms and privacy policy pages. Unset, nothing changes. When set, the invite page asks for a checkbox and `POST /console/api/signup` needs `accept_terms: true`. Each acceptance is stored in `terms_acceptance` with the version, time, IP address and user agent, and is audit logged as `terms.accepted`. Rows are only ever added.

Change the label whenever the pages change. At the next sign in, accounts whose latest accepted version differs get `terms_required: true` in the session response and the console shows a blocking page linking to `/legal/terms` and `/legal/privacy`. Until they accept, every other console endpoint answers 403 with code `terms_required`. `POST /console/api/terms/accept` records the current version for the signed in account. The Accounts page shows each account's latest accepted version.

The label is only a marker. The text of the pages is yours to write and review.

## Project deletion

Owners can disable a project, or request deletion in the Settings danger zone. The request returns a token once. After 24 hours the owner confirms with the token, which disables the project, revokes its keys and removes its members. Deletion is refused while payments are pending or a ledger balance is not zero. Both steps are audit logged.
