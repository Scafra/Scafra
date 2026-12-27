basket = { $count ->
    [one] { $name } has one thing
   *[other] { $name } has { $count } things
}
error-order-closed = The order is closed
    .detail = Make a new one instead.
