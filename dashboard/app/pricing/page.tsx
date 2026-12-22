import PricingClient from "./PricingClient";
import { impactCheckoutAvailability, starterCheckoutAvailability } from "@/lib/stripe-prices";

// Reads server-only Stripe price configuration per request, so the
// Starter and Pro + Impact cards switch from "Talk to us" to checkout as
// soon as STRIPE_PRICE_STARTER_* / STRIPE_PRICE_IMPACT_* are set (no price
// ids reach the client).
export const dynamic = "force-dynamic";

export default function PricingPage() {
  return (
    <PricingClient
      starterCheckout={starterCheckoutAvailability()}
      impactCheckout={impactCheckoutAvailability()}
    />
  );
}
