import com.mongodb.ConnectionString;
import com.mongodb.MongoClientSettings;
import com.mongodb.MongoException;
import com.mongodb.MongoSocketException;
import com.mongodb.MongoTimeoutException;
import com.mongodb.ServerAddress;
import com.mongodb.client.MongoClient;
import com.mongodb.client.MongoClients;
import com.mongodb.event.CommandListener;
import com.mongodb.event.CommandStartedEvent;
import com.mongodb.event.CommandSucceededEvent;
import com.mongodb.event.CommandFailedEvent;
import java.io.InputStream;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.charset.StandardCharsets;
import java.security.KeyStore;
import java.security.cert.CertificateFactory;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.TimeUnit;
import javax.net.ssl.SSLContext;
import javax.net.ssl.TrustManagerFactory;
import org.bson.Document;

// The listener stores only whether the command event identifies the member.
public final class SocksObserver implements CommandListener {
    final List<String> events = new ArrayList<>();
    final ServerAddress member;

    SocksObserver(int target) {
        member = new ServerAddress("localhost", target);
    }

    void record(String name, ServerAddress address, String event) {
        if ("hello".equals(name)) events.add(member.equals(address) ? event : "other-address");
    }

    @Override public void commandStarted(CommandStartedEvent e) {
        record(e.getCommandName(), e.getConnectionDescription().getServerAddress(), "start");
    }

    @Override public void commandSucceeded(CommandSucceededEvent e) {
        record(e.getCommandName(), e.getConnectionDescription().getServerAddress(), "success");
    }

    @Override public void commandFailed(CommandFailedEvent e) {
        record(e.getCommandName(), e.getConnectionDescription().getServerAddress(), "failure");
    }

    static SSLContext trusted(String ca) throws Exception {
        KeyStore store = KeyStore.getInstance(KeyStore.getDefaultType());
        store.load(null);
        try (InputStream file = Files.newInputStream(Path.of(ca))) {
            store.setCertificateEntry("local", CertificateFactory.getInstance("X.509").generateCertificate(file));
        }
        TrustManagerFactory manager = TrustManagerFactory.getInstance(TrustManagerFactory.getDefaultAlgorithm());
        manager.init(store);
        SSLContext context = SSLContext.getInstance("TLS");
        context.init(null, manager.getTrustManagers(), null);
        return context;
    }

    Document hello(int proxy, Document input) throws Exception {
        boolean uri = input.getString("form").equals("uri");
        boolean tls = input.containsKey("ca");
        boolean direct = input.getBoolean("direct");
        String user = input.getString("user");
        String password = input.getString("value");
        String url = "mongodb://localhost:" + member.getPort() + "/?tls=" + tls;
        if (direct) url += "&directConnection=true";
        if (uri) {
            url += "&proxyHost=localhost&proxyPort=" + proxy;
            if (user != null) url += "&proxyUsername=" + user + "&proxyPassword=" + password;
        }
        var settings = MongoClientSettings.builder().applyConnectionString(new ConnectionString(url))
            .addCommandListener(this)
            .applyToClusterSettings(b -> b.serverSelectionTimeout(2000, TimeUnit.MILLISECONDS))
            .applyToSocketSettings(b -> b.connectTimeout(1500, TimeUnit.MILLISECONDS)
                .readTimeout(3000, TimeUnit.MILLISECONDS));
        if (!uri) {
            settings.applyToSocketSettings(b -> b.applyToProxySettings(p -> {
                p.host("localhost").port(proxy);
                if (user != null) p.username(user).password(password);
            }));
        }
        if (tls) {
            SSLContext context = trusted(input.getString("ca"));
            settings.applyToSslSettings(b -> b.context(context));
        }
        MongoClientSettings options = settings.build();
        var endpoint = options.getSocketSettings().getProxySettings();
        if (!"localhost".equals(endpoint.getHost()) || endpoint.getPort() != proxy
                || options.getSslSettings().isEnabled() != tls
                || options.getSslSettings().isInvalidHostNameAllowed()) {
            return new Document("created", false);
        }
        Document result = new Document();
        try (MongoClient client = MongoClients.create(options)) {
            result.put("created", true);
            try {
                Document reply = client.getDatabase("admin").runCommand(new Document("hello", 1));
                result.put("result", "ok");
                result.put("writable", reply.getBoolean("isWritablePrimary"));
                result.put("set", reply.getString("setName"));
            } catch (MongoSocketException | MongoTimeoutException failure) {
                result.put("result", "network");
            } catch (MongoException failure) {
                result.put("result", "error");
            }
        }
        return result.append("events", events);
    }

    public static void main(String[] args) throws Exception {
        Document input = Document.parse(new String(System.in.readAllBytes(), StandardCharsets.UTF_8));
        int proxy = Integer.parseInt(args[0]);
        Document result;
        try {
            result = new SocksObserver(input.getInteger("target")).hello(proxy, input);
        } catch (IllegalArgumentException | IllegalStateException rejected) {
            result = new Document("created", false);
        }
        System.out.println(result.toJson());
    }
}
