# Examples

Each folder is a project of its own. All of them need Rust and nothing else:
the data is in a file, and mail is kept instead of sent.

| Folder | What it is | Begin here if you want to see |
| --- | --- | --- |
| [`minimal`](minimal) | The smallest application | what is needed at least |
| [`orders`](orders) | One API with PostgreSQL. Needs Docker | tests with a database for each |
| [`library`](library) | Books and loans, as in the guides for people from other frameworks | how Spring, ASP.NET Core and Laravel compare |
| [`monolith`](monolith) | Course booking: one program with four modules | boundaries, events and one transaction across modules |
| [`microservices`](microservices) | A catalog and an order service | calls that can fail, and how two services agree in the end |
| [`webshop`](webshop) | A shop with pages, basket, checkout and staff | templates, forms, sessions, login and mail |
| [`multi-module`](multi-module) | Modules as crates, used by an API and by a program for the terminal | sharing components between programs |

**Monolith, modules or services?** Begin with the monolith. Make a module a crate
of its own when a second program needs it. Make it a service when another team
runs it, or when it has to be released or scaled by itself. `microservices` shows
the price: without a common transaction, every step has to be saved, repeated
and undone.
