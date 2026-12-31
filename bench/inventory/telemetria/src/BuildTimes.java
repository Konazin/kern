import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.StandardOpenOption;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import javax.inject.Named;
import javax.inject.Singleton;
import org.apache.maven.eventspy.AbstractEventSpy;
import org.apache.maven.execution.ExecutionEvent;

/** Anota quanto durou cada etapa do Maven em ~/.build-times.jsonl. Não escreve nada na tela nem muda a construção. */
@Named
@Singleton
public class BuildTimes extends AbstractEventSpy {

    private final Map<Object, Long> started = new ConcurrentHashMap<>();

    @Override
    public void onEvent(Object event) {
        if (!(event instanceof ExecutionEvent execution) || execution.getMojoExecution() == null) {
            return;
        }
        String result = switch (execution.getType()) {
            case MojoStarted -> null;
            case MojoSucceeded -> "ok";
            case MojoFailed -> "failed";
            default -> "";
        };
        if (result == null) {
            started.put(execution.getMojoExecution(), System.currentTimeMillis());
        }
        Long start = started.get(execution.getMojoExecution());
        if (result == null || result.isEmpty() || start == null) {
            return;
        }
        String line = "{\"goal\":\"%s:%s\",\"start_ms\":%d,\"ms\":%d,\"result\":\"%s\"}\n".formatted(
                execution.getMojoExecution().getArtifactId(), execution.getMojoExecution().getGoal(), start,
                System.currentTimeMillis() - start, result);
        try {
            Files.writeString(Path.of(System.getenv("HOME"), ".build-times.jsonl"), line,
                    StandardOpenOption.CREATE, StandardOpenOption.APPEND);
        } catch (java.io.IOException | RuntimeException ignored) {
            // Medir nunca pode atrapalhar a construção.
        }
    }
}
