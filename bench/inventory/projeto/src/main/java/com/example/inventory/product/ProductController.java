package com.example.inventory.product;

import com.example.inventory.stock.AvailabilityResponse;
import com.example.inventory.stock.MovementResponse;
import com.example.inventory.stock.ReceiptRequest;
import com.example.inventory.stock.StockService;
import jakarta.validation.Valid;
import java.util.List;
import org.springframework.http.HttpStatus;
import org.springframework.web.bind.annotation.GetMapping;
import org.springframework.web.bind.annotation.PathVariable;
import org.springframework.web.bind.annotation.PostMapping;
import org.springframework.web.bind.annotation.RequestBody;
import org.springframework.web.bind.annotation.RequestMapping;
import org.springframework.web.bind.annotation.RequestParam;
import org.springframework.web.bind.annotation.ResponseStatus;
import org.springframework.web.bind.annotation.RestController;

@RestController
@RequestMapping("/api/products")
public class ProductController {

    private final ProductService products;
    private final StockService stock;

    public ProductController(ProductService products, StockService stock) {
        this.products = products;
        this.stock = stock;
    }

    @PostMapping
    @ResponseStatus(HttpStatus.CREATED)
    public ProductResponse create(@Valid @RequestBody CreateProductRequest request) {
        return ProductResponse.of(products.create(request));
    }

    @GetMapping
    public ProductPageResponse search(@RequestParam(defaultValue = "") String search,
            @RequestParam(defaultValue = "0") int page, @RequestParam(defaultValue = "20") int size) {
        return ProductPageResponse.of(products.search(search, Math.max(page, 0), Math.clamp(size, 1, 100)));
    }

    @GetMapping("/{sku}")
    public ProductResponse get(@PathVariable String sku) {
        return ProductResponse.of(products.get(sku));
    }

    @PostMapping("/{sku}/receipts")
    public AvailabilityResponse receive(@PathVariable String sku, @Valid @RequestBody ReceiptRequest request) {
        return stock.receive(products.get(sku), request.quantity());
    }

    @GetMapping("/{sku}/availability")
    public AvailabilityResponse availability(@PathVariable String sku) {
        return stock.availability(products.get(sku));
    }

    @GetMapping("/{sku}/history")
    public List<MovementResponse> history(@PathVariable String sku) {
        return stock.history(products.get(sku));
    }
}
