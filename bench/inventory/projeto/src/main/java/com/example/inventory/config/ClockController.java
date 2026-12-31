package com.example.inventory.config;

import jakarta.validation.Valid;
import jakarta.validation.constraints.NotNull;
import java.time.Instant;
import org.springframework.boot.autoconfigure.condition.ConditionalOnProperty;
import org.springframework.web.bind.annotation.GetMapping;
import org.springframework.web.bind.annotation.PutMapping;
import org.springframework.web.bind.annotation.RequestBody;
import org.springframework.web.bind.annotation.RequestMapping;
import org.springframework.web.bind.annotation.RestController;

/** Only exists in the test environment, where the time is set by hand. */
@RestController
@RequestMapping("/internal/clock")
@ConditionalOnProperty(name = "inventory.clock.mode", havingValue = "manual")
public class ClockController {

    private final ManualClock clock;

    public ClockController(ManualClock clock) {
        this.clock = clock;
    }

    @GetMapping
    public ClockTime now() {
        return new ClockTime(clock.instant());
    }

    @PutMapping
    public ClockTime set(@Valid @RequestBody ClockTime time) {
        clock.set(time.now());
        return now();
    }

    public record ClockTime(@NotNull Instant now) {
    }
}
