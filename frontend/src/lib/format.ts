/** Money crosses the wire as integer cents (§4); display mirrors v1 exactly:
 * `$X,XXX` in USD, no decimals. */
export function formatCents(cents: number): string {
  return new Intl.NumberFormat('en-US', {
    style: 'currency',
    currency: 'USD',
    maximumFractionDigits: 0,
  }).format(cents / 100);
}
