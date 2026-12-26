package bench;

import java.util.List;
import java.util.Map;
import java.util.Optional;

import io.micronaut.data.annotation.Id;
import io.micronaut.data.annotation.MappedEntity;
import io.micronaut.data.annotation.Query;
import io.micronaut.data.jdbc.annotation.JdbcRepository;
import io.micronaut.data.model.query.builder.sql.Dialect;
import io.micronaut.data.repository.GenericRepository;
import io.micronaut.http.annotation.Body;
import io.micronaut.http.annotation.Controller;
import io.micronaut.http.annotation.Get;
import io.micronaut.http.annotation.Put;
import io.micronaut.runtime.Micronaut;
import io.micronaut.scheduling.TaskExecutors;
import io.micronaut.scheduling.annotation.ExecuteOn;
import io.micronaut.security.annotation.Secured;
import io.micronaut.security.authentication.Authentication;
import io.micronaut.security.rules.SecurityRule;
import io.micronaut.serde.annotation.Serdeable;
import io.micronaut.views.View;
import jakarta.validation.Valid;
import jakarta.validation.constraints.Max;
import jakarta.validation.constraints.Min;
import org.jspecify.annotations.Nullable;

public class Application {
    public static void main(String[] arguments) {
        Micronaut.run(Application.class, arguments);
    }
}

@Serdeable
record Greeting(String message) {}

@Serdeable
@MappedEntity("products")
record Product(@Id long id, String name, long price, long stock) {}

@Serdeable
record Change(@Min(-100) @Max(100) long change) {}

@Serdeable
record Me(String name, boolean editor) {}

@JdbcRepository(dialect = Dialect.POSTGRES)
interface Products extends GenericRepository<Product, Long> {
    Optional<Product> findById(long id);

    @Query("select id, name, price, stock from products order by id limit 20")
    List<Product> first();

    @Query(value = "update products set stock = stock + :change where id = :id returning id, name, price, stock",
        readOnly = false)
    @Nullable Product restock(long id, long change);
}

@Controller
@Secured(SecurityRule.IS_ANONYMOUS)
class Api {
    private final Products products;

    Api(Products products) {
        this.products = products;
    }

    @Get("/json/{name}")
    Greeting json(String name) {
        return new Greeting("Hello, " + name + "!");
    }

    @Get("/products/{id}")
    @ExecuteOn(TaskExecutors.BLOCKING)
    Optional<Product> read(long id) {
        return products.findById(id);
    }

    @Put("/products/{id}/stock")
    @ExecuteOn(TaskExecutors.BLOCKING)
    @Nullable Product write(long id, @Valid @Body Change input) {
        return products.restock(id, input.change());
    }

    @Get("/page")
    @View("products")
    @ExecuteOn(TaskExecutors.BLOCKING)
    Map<String, Object> page() {
        return Map.of("products", products.first());
    }

    @Get("/me")
    @Secured(SecurityRule.IS_AUTHENTICATED)
    Me me(Authentication user) {
        return new Me(user.getName(), user.getRoles().contains("editor"));
    }
}
