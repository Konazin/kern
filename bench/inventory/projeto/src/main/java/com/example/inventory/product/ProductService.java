package com.example.inventory.product;

import com.example.inventory.error.ConflictException;
import com.example.inventory.error.NotFoundException;
import com.example.inventory.stock.StockService;
import java.time.Clock;
import org.springframework.data.domain.Page;
import org.springframework.data.domain.PageRequest;
import org.springframework.data.domain.Sort;
import org.springframework.stereotype.Service;
import org.springframework.transaction.annotation.Transactional;

@Service
public class ProductService {

    private final ProductRepository products;
    private final StockService stock;
    private final Clock clock;

    public ProductService(ProductRepository products, StockService stock, Clock clock) {
        this.products = products;
        this.stock = stock;
        this.clock = clock;
    }

    @Transactional
    public Product create(CreateProductRequest request) {
        if (products.existsBySku(request.sku())) {
            throw new ConflictException("SKU_ALREADY_EXISTS", "There is already a product with sku " + request.sku());
        }
        Product product = products.save(new Product(request.sku(), request.name(), clock.instant()));
        stock.open(product, request.initialQuantity() == null ? 0 : request.initialQuantity());
        return product;
    }

    @Transactional(readOnly = true)
    public Product get(String sku) {
        return products.findBySku(sku)
                .orElseThrow(() -> new NotFoundException("PRODUCT_NOT_FOUND", "There is no product with sku " + sku));
    }

    @Transactional(readOnly = true)
    public Page<Product> search(String text, int page, int size) {
        return products.search(text, PageRequest.of(page, size, Sort.by("sku")));
    }
}
