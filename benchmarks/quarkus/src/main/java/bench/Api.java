package bench;

import java.util.ArrayList;
import java.util.List;

import io.quarkus.qute.CheckedTemplate;
import io.quarkus.qute.TemplateInstance;
import io.quarkus.security.Authenticated;
import io.quarkus.security.identity.SecurityIdentity;
import io.smallrye.common.annotation.NonBlocking;
import io.smallrye.mutiny.Uni;
import io.vertx.mutiny.sqlclient.Pool;
import io.vertx.mutiny.sqlclient.Row;
import io.vertx.mutiny.sqlclient.RowSet;
import io.vertx.mutiny.sqlclient.Tuple;
import jakarta.enterprise.context.ApplicationScoped;
import jakarta.validation.Valid;
import jakarta.validation.constraints.Max;
import jakarta.validation.constraints.Min;
import jakarta.ws.rs.GET;
import jakarta.ws.rs.NotFoundException;
import jakarta.ws.rs.PUT;
import jakarta.ws.rs.Path;

record Greeting(String message) {}

record Product(long id, String name, long price, long stock) {}

record Change(@Min(-100) @Max(100) long change) {}

record Me(String name, boolean editor) {}

@ApplicationScoped
class Products {
    private final Pool database;

    Products(Pool database) {
        this.database = database;
    }

    private static Product product(Row row) {
        return new Product(row.getLong(0), row.getString(1), row.getLong(2), row.getLong(3));
    }

    private static Product one(RowSet<Row> rows) {
        var found = rows.iterator();
        if (!found.hasNext()) {
            throw new NotFoundException();
        }
        return product(found.next());
    }

    Uni<Product> get(long id) {
        return database.preparedQuery("select id, name, price, stock from products where id = $1")
            .execute(Tuple.of(id)).map(Products::one);
    }

    Uni<List<Product>> first() {
        return database.preparedQuery("select id, name, price, stock from products order by id limit 20")
            .execute().map(rows -> {
                var products = new ArrayList<Product>(rows.size());
                for (var row : rows) {
                    products.add(product(row));
                }
                return products;
            });
    }

    Uni<Product> restock(long id, long change) {
        return database
            .preparedQuery("update products set stock = stock + $1 where id = $2 returning id, name, price, stock")
            .execute(Tuple.of(change, id)).map(Products::one);
    }
}

@Path("/")
@NonBlocking
public class Api {
    private final Products products;
    private final SecurityIdentity user;

    Api(Products products, SecurityIdentity user) {
        this.products = products;
        this.user = user;
    }

    @CheckedTemplate(requireTypeSafeExpressions = true)
    static class Templates {
        static native TemplateInstance products(List<Product> products);
    }

    @GET
    @Path("json/{name}")
    public Greeting json(String name) {
        return new Greeting("Hello, " + name + "!");
    }

    @GET
    @Path("products/{id}")
    public Uni<Product> read(long id) {
        return products.get(id);
    }

    @PUT
    @Path("products/{id}/stock")
    public Uni<Product> write(long id, @Valid Change input) {
        return products.restock(id, input.change());
    }

    @GET
    @Path("page")
    public Uni<TemplateInstance> page() {
        return products.first().map(Templates::products);
    }

    @GET
    @Path("me")
    @Authenticated
    public Me me() {
        return new Me(user.getPrincipal().getName(), user.hasRole("editor"));
    }
}
