<?php

namespace App;

use Doctrine\DBAL\Connection;
use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;
use Symfony\Component\HttpFoundation\JsonResponse;
use Symfony\Component\HttpFoundation\Response;
use Symfony\Component\HttpKernel\Attribute\MapRequestPayload;
use Symfony\Component\Routing\Attribute\Route;

final class Products extends AbstractController
{
    public function __construct(private readonly Connection $database)
    {
    }

    #[Route('/json/{name}', methods: 'GET')]
    public function hello(string $name): JsonResponse
    {
        return new JsonResponse(['message' => "Hello, {$name}!"]);
    }

    #[Route('/products/{id<\d+>}', methods: 'GET')]
    public function read(int $id): JsonResponse
    {
        $product = $this->database->fetchAssociative('select id, name, price, stock from products where id = ?', [$id]);

        return new JsonResponse($product ?: throw $this->createNotFoundException());
    }

    #[Route('/products/{id<\d+>}/stock', methods: 'PUT')]
    public function write(int $id, #[MapRequestPayload] Change $input): JsonResponse
    {
        $product = $this->database->fetchAssociative(
            'update products set stock = stock + ? where id = ? returning id, name, price, stock',
            [$input->change, $id],
        );

        return new JsonResponse($product ?: throw $this->createNotFoundException());
    }

    #[Route('/page', methods: 'GET')]
    public function page(): Response
    {
        return $this->render('products.html.twig', [
            'products' => $this->database->fetchAllAssociative(
                'select id, name, price, stock from products order by id limit 20',
            ),
        ]);
    }

    #[Route('/me', methods: 'GET')]
    public function me(): JsonResponse
    {
        return new JsonResponse([
            'name' => $this->getUser()->getUserIdentifier(),
            'editor' => $this->isGranted('ROLE_EDITOR'),
        ]);
    }
}
