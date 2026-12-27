# [basket]
basket = { $count ->
    [one] One thing in your basket
   *[other] { $count } things in your basket
}
error-order-closed = The order is closed
    .detail = Make a new one instead.
# [/basket]
