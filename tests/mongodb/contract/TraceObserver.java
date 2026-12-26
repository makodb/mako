import com.mongodb.ConnectionString;
import com.mongodb.MongoClientSettings;
import com.mongodb.MongoException;
import com.mongodb.MongoCredential;
import com.mongodb.client.MongoClient;
import com.mongodb.client.MongoClients;
import com.mongodb.client.MongoCollection;
import com.mongodb.client.MongoCursor;
import com.mongodb.event.CommandListener;
import com.mongodb.event.CommandFailedEvent;
import com.mongodb.event.CommandStartedEvent;
import com.mongodb.event.CommandSucceededEvent;
import com.mongodb.observability.ObservabilitySettings;
import io.micrometer.observation.Observation;
import io.micrometer.observation.ObservationRegistry;
import io.micrometer.tracing.handler.DefaultTracingObservationHandler;
import io.micrometer.tracing.otel.bridge.OtelCurrentTraceContext;
import io.micrometer.tracing.otel.bridge.OtelTracer;
import io.opentelemetry.api.trace.Span;
import io.opentelemetry.sdk.common.CompletableResultCode;
import io.opentelemetry.sdk.trace.SdkTracerProvider;
import io.opentelemetry.sdk.trace.data.SpanData;
import io.opentelemetry.sdk.trace.export.SimpleSpanProcessor;
import io.opentelemetry.sdk.trace.export.SpanExporter;
import java.util.ArrayList;
import java.util.Collection;
import java.util.List;
import java.util.Set;
import java.util.concurrent.CopyOnWriteArrayList;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.logging.Handler;
import java.util.logging.Level;
import java.util.logging.LogRecord;
import java.util.logging.Logger;
import org.bson.Document;
import org.bson.BsonDocument;

// All spans stay in this process. Retain structural fields only.
public final class TraceObserver implements SpanExporter, CommandListener {
    final List<Document> spans = new CopyOnWriteArrayList<>();
    final List<Document> messages = new CopyOnWriteArrayList<>();
    final List<String> commands = new ArrayList<>();
    final CountDownLatch heartbeat = new CountDownLatch(1);
    volatile boolean done;
    final Document result = new Document();
    volatile int expectedPort;
    volatile boolean compareFind;
    volatile BsonDocument publicFind;
    final List<String> failedTypes = new CopyOnWriteArrayList<>();
    final List<String> requested = new ArrayList<>();
    final List<String> returned = new ArrayList<>();
    final List<List<Long>> finished = new ArrayList<>();
    volatile String marker;
    volatile boolean containsMarker;

    void inspect(Document row, String key, Object value) {
        if (marker != null && value.toString().contains(marker)) containsMarker = true;
        if (key.equals("exception.message") && !value.toString().isEmpty()) row.put("message", true);
        if (key.equals("exception.stacktrace") && !value.toString().isEmpty()) row.put("stack", true);
    }

    // The fixture uses an empty find filter. Compare inside the process so no
    // command bodies or session metadata are exported to the test report.
    static final Set<String> METADATA = Set.of("lsid", "$db", "$clusterTime", "signature");

    void comparePayload(Document row, String text) {
        try {
            BsonDocument decoded = BsonDocument.parse(text);
            row.put("parsed", true);
            row.put("containsFind", publicFind != null && publicFind.get("find").equals(decoded.get("find")));
            row.put("sameDocument", publicFind != null && publicFind.equals(decoded));
            row.put("noMetadata", METADATA.stream().noneMatch(decoded::containsKey));
            for (String k : METADATA) decoded.remove(k);
            row.put("publicFields", publicFind != null && publicFind.equals(decoded));
        } catch (RuntimeException malformed) {
            row.put("parsed", false);
            row.put("sameDocument", false);
            row.put("noMetadata", false);
        }
    }

    @Override public CompletableResultCode export(Collection<SpanData> group) {
        for (SpanData span : group) {
            Document row = new Document("trace", span.getTraceId()).append("id", span.getSpanId())
                .append("parent", span.getParentSpanId()).append("name", span.getName())
                .append("kind", span.getKind().name());
            span.getAttributes().forEach((k, v) -> {
                String key = k.getKey();
                inspect(row, key, v);
                if (key.equals("db.query.text")) {
                    row.put("payload", true);
                    if (compareFind && v instanceof String s) comparePayload(row, s);
                } else if (key.equals("server.port")) {
                    row.put("portMatches", v instanceof Long port && port == expectedPort);
                    row.put("portValue", Integer.toString(expectedPort).equals(v.toString()));
                } else if (Set.of("db.system.name", "db.namespace", "db.collection.name", "db.operation.summary",
                                  "db.query.summary", "network.transport", "server.address").contains(key)) {
                    if (v instanceof String) row.put(key, v);
                } else if (Set.of("db.operation.name", "db.command.name", "db.mongodb.cursor_id",
                                  "db.response.status_code", "error.type", "exception.type").contains(key)) {
                    if (key.equals("db.mongodb.cursor_id")) {
                        row.put(key, v.toString());
                        row.put("cursorInt64", v instanceof Long);
                    } else {
                        row.put(key, v instanceof String ? v : false);
                    }
                }
            });
            if (marker != null && span.getName().contains(marker)) containsMarker = true;
            for (var event : span.getEvents()) {
                if (marker != null && event.getName().contains(marker)) containsMarker = true;
                event.getAttributes().forEach((key, value) -> {
                    inspect(row, key.getKey(), value);
                    if ("exception".equals(event.getName()) && key.getKey().equals("exception.type"))
                        row.put("eventType", value instanceof String ? value : false);
                });
            }
            spans.add(row);
        }
        return CompletableResultCode.ofSuccess();
    }
    @Override public CompletableResultCode flush() { return CompletableResultCode.ofSuccess(); }
    @Override public CompletableResultCode shutdown() { return CompletableResultCode.ofSuccess(); }

    @Override public void commandStarted(CommandStartedEvent e) {
        commands.add(e.getCommandName());
        if (e.getCommandName().equals("updateUser")) result.put("hiddenStart", e.getCommand().isEmpty());
        if (compareFind && e.getCommandName().equals("find")) {
            // The event may expose an immutable raw BSON document. Its clone
            // can be immutable as well. Remove metadata on a new map only.
            BsonDocument copy = new BsonDocument();
            copy.putAll(e.getCommand());
            for (String k : METADATA) copy.remove(k);
            publicFind = copy;
        }
        if (e.getCommandName().equals("getMore")) {
            result.put("request", e.getCommand().getInt64("getMore").getValue() + "");
            requested.add(result.getString("request"));
        }
        if (e.getCommandName().equals("killCursors")) {
            result.put("closed", e.getCommand().getArray("cursors").stream()
                .map(v -> Long.toString(v.asInt64().getValue())).toList());
        }
    }
    @Override public void commandFailed(CommandFailedEvent e) {
        if (e.getCommandName().equals("find")) failedTypes.add(e.getThrowable().getClass().getName());
    }

    @Override public void commandSucceeded(CommandSucceededEvent e) {
        if (e.getCommandName().equals("updateUser")) result.put("hiddenReply", e.getResponse().isEmpty());
        if (e.getCommandName().equals("find") && e.getResponse().containsKey("cursor"))
            result.put("created", Long.toString(e.getResponse().getDocument("cursor").getInt64("id").getValue()));
        if (e.getCommandName().equals("getMore")) {
            result.put("reply", e.getResponse().getDocument("cursor").getInt64("id").getValue() + "");
            returned.add(result.getString("reply"));
        }
    }

    static String event(String text) {
        for (String op : List.of("find", "insert")) {
            for (String state : List.of("started", "succeeded", "failed")) {
                if (text.startsWith("Command \"" + op + "\" " + state)) return op + "-" + state;
            }
        }
        for (String label : List.of("Server selection started", "Server selection succeeded",
                "Server selection failed", "Waiting for server", "Waiting for suitable server",
                "Checkout started", "Connection checked out", "Connection checked in",
                "Checkout failed", "Heartbeat succeeded")) {
            if (text.startsWith(label)) return label;
        }
        return "other";
    }

    void watch() {
        Logger logger = Logger.getLogger("");
        for (Handler h : logger.getHandlers()) logger.removeHandler(h);
        logger.setLevel(Level.FINE);
        logger.addHandler(new Handler() {
            @Override public void close() {}
            @Override public void flush() {}
            @Override public void publish(LogRecord record) {
                if (!record.getLoggerName().startsWith("org.mongodb.driver.")) return;
                String message = event(record.getMessage());
                boolean after = done;
                var ctx = Span.current().getSpanContext();
                if (after && !record.getLoggerName().equals("org.mongodb.driver.cluster")) return;
                messages.add(new Document("log", record.getLoggerName()).append("event", message)
                    .append("trace", ctx.getTraceId()).append("id", ctx.getSpanId()).append("after", after));
                if (after && message.equals("Heartbeat succeeded")) heartbeat.countDown();
            }
        });
    }

    void read(MongoCursor<Document> cursor) {
        try (cursor) {
            int count = 0;
            while (cursor.hasNext()) {
                cursor.next();
                if (++count == 2 && cursor.getServerCursor() != null)
                    result.put("before", Long.toString(cursor.getServerCursor().getId()));
            }
            result.put("count", count);
        }
    }

    long exported(String operation) {
        return spans.stream().filter(s -> operation.equals(s.get("db.operation.name"))).count();
    }

    void iterate(MongoCollection<Document> collection, int batch, int test) {
        var iterable = collection.find().batchSize(batch);
        if (test == 23) {
            result.put("count", iterable.into(new ArrayList<>()).size());
            return;
        }
        try (var cursor = iterable.cursor()) {
            int count = 0;
            try {
                while (cursor.hasNext()) {
                    cursor.next();
                    if (count % batch == 0) finished.add(List.of(exported("find"), exported("getMore")));
                    count++;
                    if (test == 25) break;
                }
            } finally {
                result.put("count", count);
                result.put("beforeClose", exported("getMore"));
            }
        }
    }

    void operate(MongoClient client, Document request) {
        int test = request.getInteger("case");
        MongoCollection<Document> c = client.getDatabase(request.getString("database")).getCollection(request.getString("collection"));
        if (test >= 23 && test <= 25) {
            iterate(c, request.getInteger("batchSize"), test);
        } else if (test == 22) {
            read(c.find().cursor());
            client.getDatabase(request.getString("database")).runCommand(
                new Document("updateUser", request.getString("account"))
                    .append("customData", new Document("note", marker)));
        } else if (test == 3 || test == 12) {
            try (var session = client.startSession()) {
                session.withTransaction(() -> {
                    if (test == 3) read(c.find(session).batchSize(request.getInteger("batchSize")).cursor());
                    else c.insertOne(session, new Document("_id", 1));
                    return true;
                });
            }
        } else if (test == 4) {
            read(c.find().batchSize(request.getInteger("batchSize")).cursor());
        } else if ((test == 11 && !request.containsKey("appName")) || test == 13) {
            c.insertOne(new Document("_id", 1));
        } else {
            read(c.find().cursor());
        }
    }

    Document run(int port, Document request) throws InterruptedException {
        watch();
        expectedPort = port;
        marker = request.getString("marker");
        compareFind = (request.getInteger("case") == 20 || request.getInteger("case") == 21)
            && request.getBoolean("payload", false);
        ObservationRegistry registry = ObservationRegistry.create();
        try (SdkTracerProvider provider = SdkTracerProvider.builder()
                .addSpanProcessor(SimpleSpanProcessor.create(this)).build()) {
            OtelTracer bridge = new OtelTracer(provider.get("mongo-observer"), new OtelCurrentTraceContext(), event -> {});
            registry.observationConfig().observationHandler(new DefaultTracingObservationHandler(bridge));
            var tracing = ObservabilitySettings.micrometerBuilder().observationRegistry(registry);
            if (request.containsKey("payload")) tracing.enableCommandPayloadTracing(request.getBoolean("payload"));
            var builder = MongoClientSettings.builder().applyConnectionString(
                new ConnectionString("mongodb://127.0.0.1:" + port + "/?directConnection=true"))
                .addCommandListener(this).retryReads(request.getBoolean("retryReads", true))
                .applyToClusterSettings(b -> b.serverSelectionTimeout(
                    request.getInteger("selectionMS", 5000), TimeUnit.MILLISECONDS))
                .applyToServerSettings(b -> b.heartbeatFrequency(
                    request.getInteger("heartbeatMS", 500), TimeUnit.MILLISECONDS));
            if (request.containsKey("appName")) {
                String app = request.getString("appName");
                builder.applicationName(app).credential(MongoCredential.createScramSha256Credential(
                    app, "admin", request.getString("secret").toCharArray()));
            }
            if (request.getBoolean("registry", true)) builder.observabilitySettings(tracing.build());
            try (MongoClient client = MongoClients.create(builder.build())) {
                try {
                    if (request.containsKey("host")) {
                        Observation host = Observation.start(request.getString("host"), registry);
                        try (var scope = host.openScope()) {
                            operate(client, request);
                        } finally {
                            host.stop();
                        }
                    } else {
                        operate(client, request);
                    }
                    result.put("result", "ok");
                } catch (MongoException e) {
                    result.put("result", e.getClass().getName());
                    result.put("code", e.getCode());
                }
                // The test scope ends before any endSessions at client teardown.
                if (request.getInteger("case") == 21) result.put("scopeEnd", spans.size());
                done = true;
                if (request.getInteger("case") == 13) heartbeat.await(6, TimeUnit.SECONDS);
            }
        }
        if (compareFind && (publicFind == null || !publicFind.isString("find")))
            throw new IllegalStateException("missing started event for payload comparison");
        int count = result.getInteger("scopeEnd", spans.size());
        result.append("failedTypes", failedTypes).append("containsMarker", containsMarker);
        result.append("requested", requested).append("returned", returned).append("finished", finished);
        return result.append("spans", spans.subList(0, count)).append("commands", commands).append("messages", messages);
    }

    public static void main(String[] args) throws Exception {
        int port = Integer.parseInt(args[0]);
        Document request = Document.parse(new String(System.in.readAllBytes(), java.nio.charset.StandardCharsets.UTF_8));
        try (TraceObserver observer = new TraceObserver()) {
            System.out.println(observer.run(port, request).toJson());
        }
    }
}
