use shop_core::price_cents;

pub fn display_price() -> String {
    format!("{} cents", price_cents())
}
