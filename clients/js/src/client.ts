export interface Attempt {
  id: number;
  provider_id: number;
  method: string;
  option: string | null;
  status: string;
  amount: number;
  currency: string;
  base_amount: number;
  processing_fee: number;
  expires: string;
  paid_at: string | null;
  details: Record<string, any>;
  [key: string]: unknown;
}

export interface Refund {
  id: number;
  attempt_id: number;
  amount: number;
  currency: string;
  status: string;
  error: string | null;
  created: string;
  payment_id?: string;
}

export interface CreateWithdrawalInput {
  amount: number;
  currency?: string;
  destination?: string;
  destination_id?: number;
  provider_id?: number;
}

export interface Withdrawal {
  id: number;
  amount: number;
  currency: string;
  status: string;
  fee: number | null;
  external_id: string | null;
  error: string | null;
  destination_kind: string;
  destination_label: string;
  idempotency_key: string | null;
  provider_id: number | null;
  [key: string]: unknown;
}

export interface CurrencyBalance {
  currency: string;
  available: number;
  reserved: number;
  total: number;
}

export interface Balance {
  balances: CurrencyBalance[];
}

export interface LedgerEntry {
  id: number;
  transaction_id: number;
  account_kind: string;
  amount: number;
  currency: string;
  transaction_kind: string;
  reference_kind: string | null;
  reference_id: string | null;
  created: string;
}

export interface ListLedgerParams {
  created_from?: string;
  created_to?: string;
  kind?: string;
  reference_kind?: string;
  reference_id?: string;
  limit?: number;
}

export interface Payment {
  id: string;
  reference: string;
  amount: number;
  currency: string;
  tax: number;
  status: string;
  created: string;
  expires: string;
  paid_at: string | null;
  description: string | null;
  customer_ref: string | null;
  metadata: any;
  pay_url: string;
  disputed: boolean;
  dispute_status: DisputeStatus | null;
  attempts: Attempt[];
  refunds: Refund[];
  methods?: Array<Record<string, any>>;
  [key: string]: unknown;
}

export interface LineItemInput {
  name: string;
  description?: string;
  quantity?: number;
  unit_amount: number;
  tax_rate?: number;
  tax_amount?: number;
  sku?: string;
}

export interface CreatePaymentInput {
  reference?: string;
  amount?: number;
  currency: string;
  tax?: number;
  line_items?: LineItemInput[];
  expires_in?: number;
  description?: string;
  customer_ref?: string;
  customer_email?: string;
  metadata?: unknown;
  methods?: string[];
  success_url?: string;
  cancel_url?: string;
}

export interface CreateAttemptInput {
  method: string;
  provider_id?: number;
  option?: string;
  save_method?: boolean;
  saved_method_id?: number;
}

export interface RefundInput {
  amount?: number;
  destination?: string;
  attempt_id?: number;
  force?: boolean;
}

export interface SavedMethod {
  id: number;
  customer_ref: string;
  provider_id: number;
  brand: string | null;
  last4: string | null;
  exp_month: number | null;
  exp_year: number | null;
}

export interface ImportSavedMethodInput {
  customer_ref: string;
  provider_id: number;
  external_customer_id: string;
  external_id: string;
  brand?: string;
  last4?: string;
  exp_month?: number;
  exp_year?: number;
}

export type PlanInterval = "day" | "week" | "month" | "year";

export interface CreatePlanInput {
  name: string;
  description?: string;
  amount: number;
  currency: string;
  interval?: PlanInterval;
  interval_count?: number;
  trial_days?: number;
  grace_days?: number;
}

export interface Plan {
  id: number;
  name: string;
  description: string | null;
  amount: number;
  currency: string;
  interval: PlanInterval;
  interval_count: number;
  trial_days: number;
  grace_days: number;
  active: boolean;
  created: string;
}

export interface CreateSubscriptionInput {
  customer_ref: string;
  plan_id: number;
  saved_method_id?: number;
}

export interface ChangePlanInput {
  plan_id: number;
  proration?: "none" | "prorate";
}

export interface SubscriptionPeriod {
  index: number;
  period_start: string;
  period_end: string;
  amount: number;
  currency: string;
  status: string;
  failures: number;
  payment_id: string | null;
  paid_at: string | null;
}

export interface Subscription {
  id: number;
  customer_ref: string;
  plan_id: number;
  saved_method_id: number | null;
  status: string;
  current_period_start: string;
  current_period_end: string;
  trial_end: string | null;
  next_charge: string | null;
  cancel_at_period_end: boolean;
  credit: number;
  paused_at: string | null;
  cancelled_at: string | null;
  cancel_reason: string | null;
  created: string;
  payment_id: string | null;
  pay_url: string | null;
  periods: SubscriptionPeriod[];
}

export interface ListSubscriptionsParams {
  customer_ref?: string;
  status?: string;
  limit?: number;
  cursor?: string;
}

export interface Project {
  id: number;
  name: string;
  customer_receipts: boolean;
  [key: string]: unknown;
}

export interface Rates {
  btc: Record<string, any>;
  [key: string]: unknown;
}

export const WEBHOOK_EVENT_TYPES = [
  "payment.created",
  "payment.attempt_created",
  "payment.paid",
  "payment.marked_paid",
  "payment.cancelled",
  "payment.expired",
  "payment.late",
  "payment.late_payment",
  "payment.disputed",
  "payment.dispute_closed",
  "payment.note_added",
  "attempt.failed",
  "attempt.received",
  "refund.requested",
  "refund.completed",
  "refund.failed",
  "subscription.created",
  "subscription.updated",
  "subscription.paused",
  "subscription.resumed",
  "subscription.past_due",
  "subscription.cancelled",
  "invoice.paid",
  "invoice.failed",
  "invoice.payment_required",
  "withdrawal.requested",
  "withdrawal.approved",
  "withdrawal.paid",
  "withdrawal.completed",
  "withdrawal.failed",
  "withdrawal.rejected",
  "withdrawal.cancelled",
] as const;

export type WebhookEventType = (typeof WEBHOOK_EVENT_TYPES)[number];

export type DisputeStatus = "open" | "won" | "lost";

export interface ListPaymentsParams {
  status?: string;
  dispute_status?: DisputeStatus | "any";
  reference?: string;
  customer_ref?: string;
  created_from?: string | number;
  created_to?: string | number;
  limit?: number;
  cursor?: string;
}

export interface Page<T> {
  items: T[];
  next: string | null;
}

export interface RequestOptions {
  idempotencyKey?: string;
  signal?: AbortSignal;
}

export interface ClientOptions {
  baseUrl: string;
  apiKey: string;
  fetch?: typeof fetch;
  maxRetries?: number;
  retryBaseDelayMs?: number;
  retryMaxDelayMs?: number;
  timeoutMs?: number;
  userAgent?: string;
  sleep?: (ms: number) => Promise<void>;
}

export class GatewayError extends Error {
  readonly status: number;
  readonly code: string;
  readonly field?: string;
  readonly body: any;
  readonly retryAfter?: number;

  constructor(status: number, body: any, retryAfter?: number) {
    const detail = body?.error_detail;
    super(detail?.message ?? body?.error ?? `request failed with status ${status}`);
    this.name = "GatewayError";
    this.status = status;
    this.code = detail?.code ?? body?.code ?? "error";
    this.field = detail?.field;
    this.body = body;
    this.retryAfter = retryAfter;
  }
}

export class NetworkError extends Error {
  constructor(message: string, readonly cause?: unknown) {
    super(message);
    this.name = "NetworkError";
  }
}

export function newIdempotencyKey(): string {
  const c = (globalThis as any).crypto;
  if (c?.randomUUID) return c.randomUUID();
  return Array.from({ length: 32 }, () => Math.floor(Math.random() * 16).toString(16)).join("");
}

const RETRYABLE_STATUS = (status: number) => status === 429 || (status >= 500 && status <= 599);

export class Gateway {
  private readonly baseUrl: string;
  private readonly apiKey: string;
  private readonly fetchImpl: typeof fetch;
  private readonly maxRetries: number;
  private readonly retryBaseDelayMs: number;
  private readonly retryMaxDelayMs: number;
  private readonly timeoutMs: number;
  private readonly userAgent: string;
  private readonly sleep: (ms: number) => Promise<void>;

  constructor(options: ClientOptions) {
    this.baseUrl = options.baseUrl.replace(/\/+$/, "");
    this.apiKey = options.apiKey;
    this.fetchImpl = options.fetch ?? ((...args) => globalThis.fetch(...args));
    this.maxRetries = options.maxRetries ?? 3;
    this.retryBaseDelayMs = options.retryBaseDelayMs ?? 250;
    this.retryMaxDelayMs = options.retryMaxDelayMs ?? 8000;
    this.timeoutMs = options.timeoutMs ?? 30000;
    this.userAgent = options.userAgent ?? "payment-gateway-js/0.1.0";
    this.sleep = options.sleep ?? ((ms) => new Promise((r) => setTimeout(r, ms)));
  }

  private delayFor(attempt: number, retryAfter?: number): number {
    if (retryAfter !== undefined) return Math.min(retryAfter * 1000, this.retryMaxDelayMs);
    const exp = Math.min(this.retryBaseDelayMs * 2 ** attempt, this.retryMaxDelayMs);
    return Math.floor(exp / 2 + Math.random() * (exp / 2));
  }

  private async send(
    method: string,
    path: string,
    body?: unknown,
    options: RequestOptions = {},
  ): Promise<{ json: any; headers: Headers }> {
    const headers: Record<string, string> = {
      authorization: `Bearer ${this.apiKey}`,
      accept: "application/json",
    };
    if (typeof window === "undefined") headers["user-agent"] = this.userAgent;
    if (body !== undefined) headers["content-type"] = "application/json";
    if (options.idempotencyKey) headers["idempotency-key"] = options.idempotencyKey;
    const payload = body === undefined ? undefined : JSON.stringify(body);

    for (let attempt = 0; ; attempt++) {
      let response: Response;
      try {
        const timeout = AbortSignal.timeout(this.timeoutMs);
        const signal = options.signal ? AbortSignal.any([options.signal, timeout]) : timeout;
        response = await this.fetchImpl(this.baseUrl + path, { method, headers, body: payload, signal });
      } catch (e) {
        if (options.signal?.aborted) throw e;
        if (attempt < this.maxRetries && (method === "GET" || options.idempotencyKey)) {
          await this.sleep(this.delayFor(attempt));
          continue;
        }
        throw new NetworkError(`request to ${path} failed: ${(e as Error).message}`, e);
      }
      const text = await response.text();
      let json: any = null;
      if (text) {
        try {
          json = JSON.parse(text);
        } catch {
          json = { error: text };
        }
      }
      if (response.ok) return { json, headers: response.headers };
      const retryHeader = response.headers.get("retry-after");
      const retryAfter = retryHeader && /^\d+$/.test(retryHeader) ? Number(retryHeader) : undefined;
      const safe = method === "GET" || method === "DELETE" || options.idempotencyKey !== undefined || response.status === 429;
      if (RETRYABLE_STATUS(response.status) && safe && attempt < this.maxRetries) {
        await this.sleep(this.delayFor(attempt, retryAfter));
        continue;
      }
      throw new GatewayError(response.status, json, retryAfter);
    }
  }

  private query(params: Record<string, string | number | undefined>): string {
    const q = new URLSearchParams();
    for (const [k, v] of Object.entries(params)) if (v !== undefined) q.set(k, String(v));
    const s = q.toString();
    return s ? `?${s}` : "";
  }

  private async page<T>(path: string, params: Record<string, string | number | undefined>): Promise<Page<T>> {
    const { json, headers } = await this.send("GET", path + this.query(params));
    return { items: json as T[], next: headers.get("x-next-cursor") };
  }

  private async *iterate<T>(
    path: string,
    params: Record<string, string | number | undefined>,
  ): AsyncGenerator<T, void, undefined> {
    let cursor = params.cursor as string | undefined;
    for (;;) {
      const page = await this.page<T>(path, { ...params, cursor });
      for (const item of page.items) yield item;
      if (!page.next) return;
      cursor = page.next;
    }
  }

  async createPayment(input: CreatePaymentInput, options: RequestOptions = {}): Promise<Payment> {
    const key = options.idempotencyKey ?? newIdempotencyKey();
    return (await this.send("POST", "/v1/payments", input, { ...options, idempotencyKey: key })).json;
  }

  async getPayment(id: string): Promise<Payment> {
    return (await this.send("GET", `/v1/payments/${encodeURIComponent(id)}`, undefined)).json;
  }

  async createAttempt(id: string, input: CreateAttemptInput): Promise<Payment> {
    return (await this.send("POST", `/v1/payments/${encodeURIComponent(id)}/attempts`, input)).json;
  }

  async cancelPayment(id: string): Promise<Payment> {
    return (await this.send("POST", `/v1/payments/${encodeURIComponent(id)}/cancel`, {})).json;
  }

  async refundPayment(id: string, input: RefundInput = {}, options: { idempotencyKey?: string } = {}): Promise<Refund> {
    const key = options.idempotencyKey ?? newIdempotencyKey();
    return (await this.send("POST", `/v1/payments/${encodeURIComponent(id)}/refund`, input, { ...options, idempotencyKey: key })).json;
  }

  listPaymentsPage(params: ListPaymentsParams = {}): Promise<Page<Payment>> {
    return this.page("/v1/payments", { ...params });
  }

  listPayments(params: ListPaymentsParams = {}): AsyncGenerator<Payment, void, undefined> {
    return this.iterate("/v1/payments", { ...params });
  }

  async createWithdrawal(input: CreateWithdrawalInput, options: RequestOptions = {}): Promise<Withdrawal> {
    const key = options.idempotencyKey ?? newIdempotencyKey();
    return (await this.send("POST", "/v1/withdrawals", input, { ...options, idempotencyKey: key })).json;
  }

  async getWithdrawal(id: number): Promise<Withdrawal> {
    return (await this.send("GET", `/v1/withdrawals/${id}`, undefined)).json;
  }

  listWithdrawals(params: { status?: string; limit?: number } = {}): AsyncGenerator<Withdrawal, void, undefined> {
    return this.iterate("/v1/withdrawals", { ...params });
  }

  async getBalance(): Promise<Balance> {
    return (await this.send("GET", "/v1/balance", undefined)).json;
  }

  listLedger(params: ListLedgerParams = {}): AsyncGenerator<LedgerEntry, void, undefined> {
    return this.iterate("/v1/ledger", { ...params });
  }

  listRefunds(params: { payment_id?: string; status?: string; limit?: number } = {}): AsyncGenerator<Refund, void, undefined> {
    return this.iterate("/v1/refunds", { ...params });
  }

  listEvents(params: { type?: string; limit?: number; cursor?: string } = {}): AsyncGenerator<Record<string, any>, void, undefined> {
    return this.iterate("/v1/events", { ...params });
  }

  listMethods(params: { limit?: number } = {}): AsyncGenerator<Record<string, any>, void, undefined> {
    return this.iterate("/v1/methods", { ...params });
  }

  listSavedMethods(params: { customer_ref?: string; limit?: number } = {}): AsyncGenerator<SavedMethod, void, undefined> {
    return this.iterate("/v1/saved-methods", { ...params });
  }

  async importSavedMethod(input: ImportSavedMethodInput): Promise<SavedMethod> {
    return (await this.send("POST", "/v1/saved-methods", input)).json;
  }

  async createPlan(input: CreatePlanInput, options: RequestOptions = {}): Promise<Plan> {
    const key = options.idempotencyKey ?? newIdempotencyKey();
    return (await this.send("POST", "/v1/plans", input, { ...options, idempotencyKey: key })).json;
  }

  async getPlan(id: number): Promise<Plan> {
    return (await this.send("GET", `/v1/plans/${id}`, undefined)).json;
  }

  listPlans(params: { limit?: number; cursor?: string } = {}): AsyncGenerator<Plan, void, undefined> {
    return this.iterate("/v1/plans", { ...params });
  }

  async archivePlan(id: number): Promise<Plan> {
    return (await this.send("POST", `/v1/plans/${id}/archive`, {})).json;
  }

  async createSubscription(input: CreateSubscriptionInput, options: RequestOptions = {}): Promise<Subscription> {
    const key = options.idempotencyKey ?? newIdempotencyKey();
    return (await this.send("POST", "/v1/subscriptions", input, { ...options, idempotencyKey: key })).json;
  }

  async getSubscription(id: number): Promise<Subscription> {
    return (await this.send("GET", `/v1/subscriptions/${id}`, undefined)).json;
  }

  listSubscriptions(params: ListSubscriptionsParams = {}): AsyncGenerator<Subscription, void, undefined> {
    return this.iterate("/v1/subscriptions", { ...params });
  }

  async pauseSubscription(id: number): Promise<Subscription> {
    return (await this.send("POST", `/v1/subscriptions/${id}/pause`, {})).json;
  }

  async resumeSubscription(id: number): Promise<Subscription> {
    return (await this.send("POST", `/v1/subscriptions/${id}/resume`, {})).json;
  }

  async cancelSubscription(id: number, input: { at_period_end?: boolean } = {}): Promise<Subscription> {
    return (await this.send("POST", `/v1/subscriptions/${id}/cancel`, input)).json;
  }

  async changePlan(id: number, input: ChangePlanInput): Promise<Subscription> {
    return (await this.send("POST", `/v1/subscriptions/${id}/change-plan`, input)).json;
  }

  async getProject(): Promise<Project> {
    return (await this.send("GET", "/v1/project", undefined)).json;
  }

  async rates(): Promise<Rates> {
    return (await this.send("GET", "/v1/rates", undefined)).json;
  }

  async deleteSavedMethod(id: number): Promise<void> {
    await this.send("DELETE", `/v1/saved-methods/${id}`, undefined);
  }

  async chargeSavedMethod(id: number, input: CreatePaymentInput, options: RequestOptions = {}): Promise<Payment> {
    const key = options.idempotencyKey ?? newIdempotencyKey();
    return (await this.send("POST", `/v1/saved-methods/${id}/charge`, input, { ...options, idempotencyKey: key })).json;
  }
}
