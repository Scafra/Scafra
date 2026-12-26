/// Makes values with sensible contents, for tests and for `#[seed]`.
///
/// ```
/// use scafra_data::Factory;
///
/// #[derive(Clone)]
/// struct Customer { name: String, city: String }
///
/// impl Factory for Customer {
///     fn make(number: u32) -> Self {
///         Self { name: format!("Customer {number}"), city: "Aarhus".to_owned() }
///     }
/// }
///
/// let one = Customer { city: "Odense".to_owned(), ..Customer::make(1) };
/// let many = Customer::many(50);
/// assert_eq!((one.name.as_str(), many.len()), ("Customer 1", 50));
/// ```
///
/// Save them with `insert` or `insert_all` of the repository.
pub trait Factory: Sized {
    /// Two numbers must give values that can be saved next to each other.
    fn make(number: u32) -> Self;

    /// Numbers from 1 and up.
    fn many(count: u32) -> Vec<Self> {
        (1..=count).map(Self::make).collect()
    }
}
