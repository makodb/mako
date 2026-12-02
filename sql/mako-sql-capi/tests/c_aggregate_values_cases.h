/* Typed aggregate observations from pinned SQLite 3.50.4. */
static const char *const expected_values[] = {
    "{\"case\":\"null\",\"prepare\":0,\"first\":100,\"type\":5,\"bytes\":0,\"hex\":\"\",\"terminal\":101,\"cleanup\":0,\"close\":0,\"steps\":1,\"finals\":1,\"destroyed\":1}\n",
    "{\"case\":\"integer\",\"prepare\":0,\"first\":100,\"type\":1,\"bytes\":2,\"hex\":\"3432\",\"terminal\":101,\"cleanup\":0,\"close\":0,\"steps\":1,\"finals\":1,\"destroyed\":1}\n",
    "{\"case\":\"minimum_integer\",\"prepare\":0,\"first\":100,\"type\":1,\"bytes\":20,\"hex\":\"2D39323233333732303336383534373735383038\",\"terminal\":101,\"cleanup\":0,\"close\":0,\"steps\":1,\"finals\":1,\"destroyed\":1}\n",
    "{\"case\":\"maximum_integer\",\"prepare\":0,\"first\":100,\"type\":1,\"bytes\":19,\"hex\":\"39323233333732303336383534373735383037\",\"terminal\":101,\"cleanup\":0,\"close\":0,\"steps\":1,\"finals\":1,\"destroyed\":1}\n",
    "{\"case\":\"real\",\"prepare\":0,\"first\":100,\"type\":2,\"bytes\":3,\"hex\":\"312E35\",\"terminal\":101,\"cleanup\":0,\"close\":0,\"steps\":1,\"finals\":1,\"destroyed\":1}\n",
    "{\"case\":\"text\",\"prepare\":0,\"first\":100,\"type\":3,\"bytes\":5,\"hex\":\"68656C6C6F\",\"terminal\":101,\"cleanup\":0,\"close\":0,\"steps\":1,\"finals\":1,\"destroyed\":1}\n",
    "{\"case\":\"utf8\",\"prepare\":0,\"first\":100,\"type\":3,\"bytes\":5,\"hex\":\"636166C3A9\",\"terminal\":101,\"cleanup\":0,\"close\":0,\"steps\":1,\"finals\":1,\"destroyed\":1}\n",
    "{\"case\":\"blob\",\"prepare\":0,\"first\":100,\"type\":4,\"bytes\":3,\"hex\":\"0001FF\",\"terminal\":101,\"cleanup\":0,\"close\":0,\"steps\":1,\"finals\":1,\"destroyed\":1}\n",
    "{\"case\":\"text_nul\",\"prepare\":0,\"first\":100,\"type\":3,\"bytes\":3,\"hex\":\"610062\",\"terminal\":101,\"cleanup\":0,\"close\":0,\"steps\":1,\"finals\":1,\"destroyed\":1}\n",
    "{\"case\":\"empty_text\",\"prepare\":0,\"first\":100,\"type\":3,\"bytes\":0,\"hex\":\"\",\"terminal\":101,\"cleanup\":0,\"close\":0,\"steps\":1,\"finals\":1,\"destroyed\":1}\n",
    "{\"case\":\"empty_blob\",\"prepare\":0,\"first\":100,\"type\":4,\"bytes\":0,\"hex\":\"\",\"terminal\":101,\"cleanup\":0,\"close\":0,\"steps\":1,\"finals\":1,\"destroyed\":1}\n",
};
