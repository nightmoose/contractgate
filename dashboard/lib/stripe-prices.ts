import type { ConfiguredPrices } from "./billing-plan";

/** Which billing periods have a Stripe price configured. */
export type PeriodCheckout = { monthly: boolean; annual: boolean };

// Pro prices: one Stripe product ("Pro") serves DataContractGate and
// AISchemaGate (decided 2026-10-12). STRIPE_PRICE_PRO_* is the name going
// forward; STRIPE_PRICE_GROWTH_* is still read so a deploy works whichever
// name Vercel has. Server-only.
export function proPriceMonthly(): string | undefined {
  return process.env.STRIPE_PRICE_PRO_MONTHLY || process.env.STRIPE_PRICE_GROWTH_MONTHLY;
}

export function proPriceAnnual(): string | undefined {
  return process.env.STRIPE_PRICE_PRO_ANNUAL || process.env.STRIPE_PRICE_GROWTH_ANNUAL;
}

// Starter ($39/mo, $384/yr): one Stripe product for both products. Unset
// means self-serve checkout is off; the pricing card shows "Talk to us".
// Server-only.
export function starterPriceMonthly(): string | undefined {
  return process.env.STRIPE_PRICE_STARTER_MONTHLY || undefined;
}

export function starterPriceAnnual(): string | undefined {
  return process.env.STRIPE_PRICE_STARTER_ANNUAL || undefined;
}

/** Which Starter billing periods can start a Stripe Checkout. */
export function starterCheckoutAvailability(): PeriodCheckout {
  return { monthly: !!starterPriceMonthly(), annual: !!starterPriceAnnual() };
}

// Pro + Impact (stored plan `impact`): one Stripe product with a monthly
// ($499) and an annual ($4,990) recurring price. Unset means self-serve
// checkout is off; the pricing card shows "Talk to us" instead. Server-only.
export function impactPriceMonthly(): string | undefined {
  return process.env.STRIPE_PRICE_IMPACT_MONTHLY || undefined;
}

export function impactPriceAnnual(): string | undefined {
  return process.env.STRIPE_PRICE_IMPACT_ANNUAL || undefined;
}

/** Which Pro + Impact billing periods can start a Stripe Checkout. */
export function impactCheckoutAvailability(): PeriodCheckout {
  return { monthly: !!impactPriceMonthly(), annual: !!impactPriceAnnual() };
}

export function configuredPrices(): ConfiguredPrices {
  return {
    starter: [starterPriceMonthly(), starterPriceAnnual()],
    pro: [proPriceMonthly(), proPriceAnnual()],
    impact: [impactPriceMonthly(), impactPriceAnnual()],
  };
}
