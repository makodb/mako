import com.mongodb.ConnectionString;
import com.mongodb.MongoClientSettings;
import com.mongodb.MongoException;
import com.mongodb.MongoServerException;
import com.mongodb.ServerAddress;
import com.mongodb.client.MongoClient;
import com.mongodb.client.MongoClients;
import com.mongodb.connection.ServerDescription;
import com.mongodb.connection.ServerType;
import com.mongodb.event.CommandFailedEvent;
import com.mongodb.event.CommandListener;
import com.mongodb.event.CommandStartedEvent;
import com.mongodb.event.CommandSucceededEvent;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.CopyOnWriteArrayList;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;
import org.bson.Document;

// Compare the driver's public exception address with independent command
// monitoring. Only the two owned loopback routers are accepted.
public final class OriginObserver implements CommandListener {
    private final List<ServerAddress> endpoints;
    private final String command;
    private final List<Integer> started = new CopyOnWriteArrayList<>();
    private final List<Integer> failed = new CopyOnWriteArrayList<>();
    private final List<Integer> codes = new CopyOnWriteArrayList<>();
    private final AtomicInteger refused = new AtomicInteger();

    private OriginObserver(int first, int second, String command) {
        endpoints = List.of(new ServerAddress("127.0.0.1", first), new ServerAddress("127.0.0.1", second));
        this.command = command;
    }

    @Override
    public void commandStarted(CommandStartedEvent event) {
        if (command.equals(event.getCommandName())) {
            started.add(endpoints.indexOf(event.getConnectionDescription().getServerAddress()));
        }
    }

    @Override
    public void commandFailed(CommandFailedEvent event) {
        if (command.equals(event.getCommandName())) {
            failed.add(endpoints.indexOf(event.getConnectionDescription().getServerAddress()));
            codes.add(event.getThrowable() instanceof MongoException error ? error.getCode() : -1);
        }
    }

    @Override
    public void commandSucceeded(CommandSucceededEvent event) {}

    private Document observe(Document request) throws Exception {
        boolean retry = request.getBoolean("retry");
        boolean block = request.getBoolean("unavailable");
        String uri = "mongodb://" + endpoints.get(0) + "," + endpoints.get(1) + "/";
        MongoClientSettings settings = MongoClientSettings.builder()
            .applyConnectionString(new ConnectionString(uri))
            .applicationName(request.getString("appName"))
            .retryReads(retry).retryWrites(retry).addCommandListener(this)
            .applyToClusterSettings(cluster -> cluster
                .serverSelectionTimeout(1400, TimeUnit.MILLISECONDS)
                .serverSelector(description -> {
                    List<ServerDescription> available = new ArrayList<>();
                    if (started.isEmpty()) {
                        for (ServerDescription server : description.getServerDescriptions()) {
                            if (server.getAddress().equals(endpoints.get(0))) available.add(server);
                        }
                    } else if (block) {
                        refused.incrementAndGet();
                    } else {
                        available.addAll(description.getServerDescriptions());
                    }
                    return available;
                })).build();
        Document sample = new Document("result", "success").append("origin", null).append("code", null);
        try (MongoClient client = MongoClients.create(settings)) {
            long until = System.nanoTime() + TimeUnit.SECONDS.toNanos(8);
            while (client.getClusterDescription().getServerDescriptions().stream()
                    .filter(sd -> sd.getType() == ServerType.SHARD_ROUTER).count() != 2) {
                if (System.nanoTime() >= until) throw new IllegalStateException("router discovery incomplete");
                Thread.sleep(10);
            }
            var collection = client.getDatabase("attempt_origin").getCollection("calls");
            try {
                if (command.equals("find")) collection.find(new Document("_id", 1)).first();
                else if (command.equals("insert")) collection.insertOne(new Document("_id", 1));
                else throw new IllegalArgumentException("non-registered method");
            } catch (MongoServerException error) {
                sample.put("result", "server");
                sample.put("origin", endpoints.indexOf(error.getServerAddress()));
                sample.put("code", error.getCode());
            } catch (MongoException error) {
                sample.put("result", "driver");
                sample.put("code", error.getCode());
            }
        }
        return sample.append("started", started).append("failed", failed).append("codes", codes)
            .append("refused", refused.get() > 0);
    }

    public static void main(String[] args) throws Exception {
        int first = Integer.parseInt(args[0]);
        Document request = Document.parse(new String(System.in.readAllBytes(), java.nio.charset.StandardCharsets.UTF_8));
        var observer = new OriginObserver(first, request.getInteger("second"), request.getString("command"));
        System.out.print(observer.observe(request).toJson());
    }
}
