basket = { $count ->
    [one] { $name } har én ting
   *[other] { $name } har { $count } ting
}
error-order-closed = Ordren er lukket
    .detail = Lav en ny i stedet.
