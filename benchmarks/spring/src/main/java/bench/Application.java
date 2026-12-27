package bench;

import java.nio.charset.StandardCharsets;
import java.util.List;
import javax.crypto.spec.SecretKeySpec;

import jakarta.validation.Valid;
import jakarta.validation.constraints.Max;
import jakarta.validation.constraints.Min;
import org.springframework.beans.factory.annotation.Value;
import org.springframework.boot.SpringApplication;
import org.springframework.boot.autoconfigure.SpringBootApplication;
import org.springframework.context.annotation.Bean;
import org.springframework.http.HttpStatus;
import org.springframework.jdbc.core.simple.JdbcClient;
import org.springframework.security.config.Customizer;
import org.springframework.security.config.annotation.web.builders.HttpSecurity;
import org.springframework.security.config.http.SessionCreationPolicy;
import org.springframework.security.core.annotation.AuthenticationPrincipal;
import org.springframework.security.oauth2.jwt.Jwt;
import org.springframework.security.oauth2.jwt.JwtDecoder;
import org.springframework.security.oauth2.jwt.NimbusJwtDecoder;
import org.springframework.security.web.SecurityFilterChain;
import org.springframework.stereotype.Controller;
import org.springframework.stereotype.Repository;
import org.springframework.ui.Model;
import org.springframework.web.bind.annotation.GetMapping;
import org.springframework.web.bind.annotation.PathVariable;
import org.springframework.web.bind.annotation.PutMapping;
import org.springframework.web.bind.annotation.RequestBody;
import org.springframework.web.bind.annotation.RestController;
import org.springframework.web.server.ResponseStatusException;

@SpringBootApplication
public class Application {
    public static void main(String[] arguments) {
        SpringApplication.run(Application.class, arguments);
    }

    @Bean
    SecurityFilterChain security(HttpSecurity http) throws Exception {
        return http
            .authorizeHttpRequests(requests -> requests.requestMatchers("/me").authenticated().anyRequest().permitAll())
            .csrf(csrf -> csrf.disable())
            .sessionManagement(session -> session.sessionCreationPolicy(SessionCreationPolicy.STATELESS))
            .oauth2ResourceServer(server -> server.jwt(Customizer.withDefaults()))
            .build();
    }

    @Bean
    JwtDecoder decoder(@Value("${JWT_SECRET}") String secret) {
        var key = new SecretKeySpec(secret.getBytes(StandardCharsets.UTF_8), "HmacSHA256");
        return NimbusJwtDecoder.withSecretKey(key).build();
    }
}

record Greeting(String message) {}

record Product(long id, String name, long price, long stock) {}

record Change(@Min(-100) @Max(100) long change) {}

record Me(String name, boolean editor) {}

@Repository
class Products {
    private final JdbcClient database;

    Products(JdbcClient database) {
        this.database = database;
    }

    Product get(long id) {
        return database.sql("select id, name, price, stock from products where id = ?")
            .param(id).query(Product.class).optional()
            .orElseThrow(() -> new ResponseStatusException(HttpStatus.NOT_FOUND));
    }

    List<Product> first() {
        return database.sql("select id, name, price, stock from products order by id limit 20")
            .query(Product.class).list();
    }

    Product restock(long id, long change) {
        return database.sql("update products set stock = stock + ? where id = ? returning id, name, price, stock")
            .param(change).param(id).query(Product.class).optional()
            .orElseThrow(() -> new ResponseStatusException(HttpStatus.NOT_FOUND));
    }
}

@RestController
class Api {
    private final Products products;

    Api(Products products) {
        this.products = products;
    }

    @GetMapping("/json/{name}")
    Greeting json(@PathVariable String name) {
        return new Greeting("Hello, " + name + "!");
    }

    @GetMapping("/products/{id}")
    Product read(@PathVariable long id) {
        return products.get(id);
    }

    @PutMapping("/products/{id}/stock")
    Product write(@PathVariable long id, @Valid @RequestBody Change input) {
        return products.restock(id, input.change());
    }

    @GetMapping("/me")
    Me me(@AuthenticationPrincipal Jwt user) {
        return new Me(user.getSubject(), user.getClaimAsStringList("roles").contains("editor"));
    }
}

@Controller
class Pages {
    private final Products products;

    Pages(Products products) {
        this.products = products;
    }

    @GetMapping("/page")
    String page(Model model) {
        model.addAttribute("products", products.first());
        return "products";
    }
}
