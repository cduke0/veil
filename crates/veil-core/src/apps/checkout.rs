//! Checkout and saved-payment pages: hosted checkouts (Stripe, PayPal,
//! Shopify, Amazon...) and any site's `/checkout` or `/payment` page,
//! hidden whole as `checkout_page`.
//!
//! Path rules are careful about false positives: they match whole path
//! segments only, never on documentation, blogs, help centres, code hosts,
//! search engines or the payment companies' own marketing sites.

use super::split_url;

/// Hosts that are a checkout or a payment page wherever you are on them
/// (subdomains match).
const CHECKOUT_HOSTS: &[&str] = &[
    "checkout.stripe.com",
    "buy.stripe.com",
    "invoice.stripe.com",
    "pay.stripe.com",
    "checkout.shopify.com",
    "pay.shopify.com",
    "checkout.paypal.com",
    "pay.amazon.com",
    "payments.amazon.com",
    "checkout.square.site",
    "square.link",
    "checkout.steampowered.com",
    "checkout.paddle.com",
    "buy.paddle.com",
    "checkout.razorpay.com",
    "secure.2checkout.com",
    "checkout.lemonsqueezy.com",
    "checkout.chargebee.com",
    "billing.stripe.com",
    "pay.gocardless.com",
    "secure.checkout.visa.com",
    "pay.apple.com",
];

/// Host and path fragments (lowercase path contains one of them).
const CHECKOUT_PATHS: &[(&str, &[&str])] = &[
    (
        "paypal.com",
        &[
            "/checkoutnow",
            "/checkoutweb",
            "/webapps/hermes",
            "/pay",
            "/myaccount/money",
            "/myaccount/wallet",
        ],
    ),
    ("shop.app", &["/checkout", "/pay"]),
    ("store.epicgames.com", &["/purchase"]),
    (
        "store.steampowered.com",
        &["/checkout", "/account/addfunds"],
    ),
    ("store.ubisoft.com", &["/checkout", "/cart"]),
    ("checkout.ea.com", &["/"]),
    ("ebay.com", &["/checkout", "/pay"]),
    ("pay.ebay.com", &["/"]),
    ("aliexpress.com", &["/order/confirm"]),
];

/// Paths on any Amazon store (`amazon.<tld>`, `smile.amazon.<tld>`):
/// checkout, saved payment methods and the address book.
const AMAZON_PATHS: &[&str] = &[
    "/gp/buy/",
    "/checkout/",
    "/cpe/yourpayments",
    "/cpe/managepaymentmethods",
    "/a/addresses",
    "/gp/css/account/address",
    "/gp/your-account/payment",
];

/// Top-level domains of Amazon's stores.
const AMAZON_TLDS: &[&str] = &[
    "com", "co.uk", "ca", "com.au", "de", "fr", "it", "es", "nl", "se", "pl", "be", "ie", "co.jp",
    "in", "com.mx", "com.br", "sg", "ae", "sa", "com.tr", "eg", "cn",
];

/// Path segments that make any site's page a checkout or payment page.
const CHECKOUT_SEGMENTS: &[&str] = &[
    "checkout",
    "checkouts",
    "payment",
    "payments",
    "payment-method",
    "payment-methods",
    "payment_method",
    "payment_methods",
    "paymentmethods",
    "payment-details",
    "payment-info",
    "billing-details",
    "secure-checkout",
    "express-checkout",
    "onepagecheckout",
];

/// A path segment that makes the page about payments rather than a payment
/// form: documentation, articles, marketing.
const NOT_A_FORM_SEGMENTS: &[&str] = &[
    "docs",
    "doc",
    "documentation",
    "developer",
    "developers",
    "api",
    "apis",
    "reference",
    "guide",
    "guides",
    "tutorial",
    "tutorials",
    "blog",
    "blogs",
    "news",
    "press",
    "help",
    "support",
    "faq",
    "faqs",
    "kb",
    "learn",
    "wiki",
    "article",
    "articles",
    "changelog",
    "pricing",
    "features",
    "solutions",
    "integrations",
    "plugins",
    "templates",
    "examples",
    "samples",
    "search",
    "tag",
    "tags",
    "topics",
    "questions",
    "issues",
    "pull",
    "tree",
    "blob",
    "commit",
    "releases",
];

/// First host labels of sites that write about payments rather than take
/// them.
const NOT_A_FORM_LABELS: &[&str] = &[
    "docs",
    "doc",
    "developer",
    "developers",
    "dev",
    "api",
    "help",
    "support",
    "blog",
    "learn",
    "community",
    "forum",
    "forums",
    "status",
    "news",
    "wiki",
];

/// Hosts never matched by the generic path rules: code hosts, search
/// engines, encyclopedias, video sites and payment companies' marketing
/// sites (their real checkouts have hosts of their own, above).
const NOT_A_FORM_HOSTS: &[&str] = &[
    "github.com",
    "gitlab.com",
    "bitbucket.org",
    "stackoverflow.com",
    "stackexchange.com",
    "npmjs.com",
    "crates.io",
    "docs.rs",
    "pypi.org",
    "wikipedia.org",
    "medium.com",
    "dev.to",
    "youtube.com",
    "reddit.com",
    "google.com",
    "bing.com",
    "duckduckgo.com",
    "stripe.com",
    "shopify.com",
    "checkout.com",
    "adyen.com",
    "braintreepayments.com",
    "paddle.com",
    "woocommerce.com",
    "bigcommerce.com",
    "razorpay.com",
    "mollie.com",
    "gocardless.com",
    "squareup.com",
];

/// Is this page a checkout or saved-payment page?
pub fn is_checkout_url(url: &str) -> bool {
    let (scheme, host, path) = split_url(url);
    if !matches!(scheme.as_deref(), None | Some("http" | "https")) || host.is_empty() {
        return false;
    }
    if on_domain(&host, CHECKOUT_HOSTS) {
        return true;
    }
    for (domain, paths) in CHECKOUT_PATHS {
        if under(&host, domain) && paths.iter().any(|p| path.contains(p)) {
            return true;
        }
    }
    if is_amazon(&host) && AMAZON_PATHS.iter().any(|p| path.contains(p)) {
        return true;
    }
    if NOT_A_FORM_HOSTS.iter().any(|d| under(&host, d))
        || host
            .split('.')
            .next()
            .is_some_and(|l| NOT_A_FORM_LABELS.contains(&l))
    {
        return false;
    }
    // Single-page apps route in the fragment: "/#/checkout".
    let route = fragment_route(url);
    generic_path(&path) || route.is_some_and(|r| generic_path(&r))
}

fn generic_path(path: &str) -> bool {
    let segments: Vec<&str> = path
        .split('/')
        .map(|s| s.split(';').next().unwrap_or(s))
        .filter(|s| !s.is_empty())
        .collect();
    if segments.iter().any(|s| NOT_A_FORM_SEGMENTS.contains(s)) {
        return false;
    }
    segments.iter().enumerate().any(|(i, s)| {
        CHECKOUT_SEGMENTS.contains(s)
            // "/pay" and "/pay/<invoice>", not "/blog/pay".
            || (i == 0 && *s == "pay")
    })
}

/// The path-like part of a fragment ("#/checkout/step-2", "#!/payment").
fn fragment_route(url: &str) -> Option<String> {
    let frag = url.split_once('#')?.1;
    let frag = frag.strip_prefix('!').unwrap_or(frag);
    if !frag.starts_with('/') {
        return None;
    }
    let end = frag.find('?').unwrap_or(frag.len());
    Some(frag[..end].to_lowercase())
}

fn under(host: &str, domain: &str) -> bool {
    host == domain || host.ends_with(&format!(".{domain}"))
}

fn on_domain(host: &str, domains: &[&str]) -> bool {
    domains.iter().any(|d| under(host, d))
}

/// `amazon.<tld>` and its subdomains (`www.`, `smile.`).
fn is_amazon(host: &str) -> bool {
    AMAZON_TLDS
        .iter()
        .any(|tld| under(host, &format!("amazon.{tld}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosted_checkouts() {
        for u in [
            "https://checkout.stripe.com/c/pay/cs_test_a1b2c3#fidkdWxOYHwnPyd1blpxYHZxWjA0",
            "buy.stripe.com/test_14k5nB",
            "https://www.paypal.com/checkoutnow?token=EC-1AB23456CD789012E",
            "https://www.paypal.com/webapps/hermes?token=xyz",
            "https://example-shop.myshopify.com/checkouts/cn/Z2NwLXVzLWVhc3Qx",
            "https://shop.example.com/checkouts/c/abc123/information",
            "https://shop.example.com/12345678/checkouts/abcdef0123456789",
            "https://www.amazon.com/gp/buy/spc/handlers/display.html?hasWorkingJavascript=1",
            "https://www.amazon.co.uk/cpe/yourpayments/wallet?ref_=ya_d_c_pmt_mpo",
            "https://www.amazon.com.au/a/addresses?ref_=ya_d_l_addr",
            "https://www.amazon.de/checkout/p/p-123/pay",
            "https://pay.amazon.com/signin",
            "https://store.steampowered.com/checkout/?purchasetype=self",
            "https://checkout.steampowered.com/checkout/approvetxn/123/",
            "https://store.epicgames.com/purchase?offers=1-abc",
        ] {
            assert!(is_checkout_url(u), "{u}");
        }
    }

    #[test]
    fn generic_checkout_and_payment_paths() {
        for u in [
            "https://www.example-store.com/checkout",
            "https://example-store.com/en-au/checkout/shipping",
            "https://shop.example.org/cart/checkout?step=payment",
            "https://example.com/account/payment-methods",
            "https://example.com/settings/billing/payment_methods",
            "https://example.com/order/123/payment",
            "https://example.com/pay/inv_123",
            "https://app.example.io/#/checkout/step-2",
            "https://app.example.io/#!/payment",
            "https://example.com/Checkout/Shipping;jsessionid=abc",
        ] {
            assert!(is_checkout_url(u), "{u}");
        }
    }

    #[test]
    fn not_checkouts() {
        for u in [
            "https://stripe.com/payments",
            "https://stripe.com/docs/payments/checkout",
            "https://docs.stripe.com/payments/checkout",
            "https://www.shopify.com/checkout",
            "https://www.checkout.com/payments",
            "https://github.com/actions/checkout",
            "https://github.com/example/payments/tree/main",
            "https://stackoverflow.com/questions/1/checkout-a-branch",
            "https://www.google.com/search?q=checkout",
            "https://example.com/blog/how-we-built-checkout",
            "https://example.com/docs/api/payments",
            "https://help.example.com/payments",
            "https://developer.example.com/checkout",
            "https://example.com/products/payment-terminal",
            "https://example.com/blog/pay",
            "https://example.com/paycheck-calculator",
            "https://www.amazon.com/dp/B000000000",
            "https://www.amazon.com/",
            "https://example.com/#section-checkout",
            "chrome://settings/payments",
            "file:///C:/checkout/notes.txt",
            "",
        ] {
            assert!(!is_checkout_url(u), "{u}");
        }
    }
}
