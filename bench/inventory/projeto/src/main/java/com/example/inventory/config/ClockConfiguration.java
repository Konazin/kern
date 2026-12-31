package com.example.inventory.config;

import java.time.Clock;
import org.springframework.boot.autoconfigure.condition.ConditionalOnProperty;
import org.springframework.context.annotation.Bean;
import org.springframework.context.annotation.Configuration;

@Configuration
public class ClockConfiguration {

    @Bean
    @ConditionalOnProperty(name = "inventory.clock.mode", havingValue = "system", matchIfMissing = true)
    Clock systemClock() {
        return Clock.systemUTC();
    }

    @Bean
    @ConditionalOnProperty(name = "inventory.clock.mode", havingValue = "manual")
    ManualClock manualClock() {
        return new ManualClock();
    }
}
