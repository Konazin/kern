package com.example.inventory.support;

import static org.springframework.test.web.servlet.request.MockMvcRequestBuilders.get;
import static org.springframework.test.web.servlet.request.MockMvcRequestBuilders.post;

import com.example.inventory.config.ManualClock;
import com.fasterxml.jackson.databind.JsonNode;
import com.fasterxml.jackson.databind.ObjectMapper;
import java.time.Instant;
import java.util.UUID;
import org.junit.jupiter.api.BeforeEach;
import org.springframework.beans.factory.annotation.Autowired;
import org.springframework.boot.test.autoconfigure.web.servlet.AutoConfigureMockMvc;
import org.springframework.boot.test.context.SpringBootTest;
import org.springframework.context.annotation.Import;
import org.springframework.http.MediaType;
import org.springframework.test.context.TestPropertySource;
import org.springframework.test.web.servlet.MockMvc;
import org.springframework.test.web.servlet.ResultActions;

/** The whole application over a real PostgreSQL, with a clock that the test controls. */
@SpringBootTest
@AutoConfigureMockMvc
@Import(LocalPostgres.class)
@TestPropertySource(properties = {"inventory.clock.mode=manual", "inventory.reservation.expiration-interval=PT1H"})
public abstract class ApiTest {

    protected static final Instant START = Instant.parse("2026-03-02T12:00:00Z");

    @Autowired
    protected MockMvc mvc;

    @Autowired
    protected ObjectMapper json;

    @Autowired
    protected ManualClock clock;

    @BeforeEach
    void resetClock() {
        clock.set(START);
    }

    /** Creates a product with a sku that no other test uses. */
    protected String product(int quantity) throws Exception {
        String sku = "SKU-" + UUID.randomUUID().toString().substring(0, 8);
        send("/api/products", """
                {"sku": "%s", "name": "Test product", "initialQuantity": %d}""".formatted(sku, quantity));
        return sku;
    }

    protected ResultActions send(String path, String body) throws Exception {
        return mvc.perform(post(path).contentType(MediaType.APPLICATION_JSON).content(body));
    }

    protected JsonNode read(String path) throws Exception {
        return read(mvc.perform(get(path)));
    }

    protected JsonNode read(ResultActions result) throws Exception {
        return json.readTree(result.andReturn().getResponse().getContentAsString());
    }
}
